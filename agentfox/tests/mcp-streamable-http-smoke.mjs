#!/usr/bin/env node

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { request as httpRequest } from "node:http";
import { createServer as createHttpsServer } from "node:https";
import { createServer as createNetServer } from "node:net";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import { createInterface } from "node:readline";

const scope = process.env.AGENTFOX_MCP_SMOKE_SCOPE ?? "both";
assert(["both", "http", "stdio"].includes(scope), `unknown MCP smoke scope: ${scope}`);
const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "usage: mcp-streamable-http-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(agent), `agentfox binary does not exist: ${agent}`);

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

const state = mkdtempSync(join(tmpdir(), "agentfox-mcp-http-"));
const port = await freePort();
const base = `http://127.0.0.1:${port}`;
const token = "mcp-http-test-token";
const certificate = join(state, "oauth-ca.pem");
const caKey = join(state, "oauth-ca-key.pem");
const serverCertificate = join(state, "oauth-server.pem");
const serverKey = join(state, "oauth-server-key.pem");
const serverRequest = join(state, "oauth-server.csr");
execFileSync("openssl", [
  "req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes", "-days", "1",
  "-subj", "/CN=AgentFox test CA",
  "-addext", "basicConstraints=critical,CA:TRUE",
  "-addext", "keyUsage=critical,keyCertSign,cRLSign",
  "-keyout", caKey, "-out", certificate,
], { stdio: "ignore" });
execFileSync("openssl", [
  "req", "-new", "-newkey", "rsa:2048", "-sha256", "-nodes",
  "-subj", "/CN=localhost",
  "-addext", "basicConstraints=critical,CA:FALSE",
  "-addext", "keyUsage=critical,digitalSignature,keyEncipherment",
  "-addext", "extendedKeyUsage=serverAuth",
  "-addext", "subjectAltName=IP:127.0.0.1,DNS:localhost",
  "-keyout", serverKey, "-out", serverRequest,
], { stdio: "ignore" });
execFileSync("openssl", [
  "x509", "-req", "-sha256", "-days", "1", "-copy_extensions", "copy",
  "-in", serverRequest, "-CA", certificate, "-CAkey", caKey, "-CAcreateserial",
  "-out", serverCertificate,
], { stdio: "ignore" });
const introspections = [];
const oauth = createHttpsServer({ cert: readFileSync(serverCertificate), key: readFileSync(serverKey) }, (request, response) => {
  let body = "";
  request.setEncoding("utf8");
  request.on("data", chunk => (body += chunk));
  request.on("end", () => {
    const requestedToken = new URLSearchParams(body).get("token");
    introspections.push({ authorization: request.headers.authorization, token: requestedToken });
    const claims = requestedToken === token
      ? { active: true, aud: [`${base}/mcp`], scope: "openid agentfox:control", sub: "alice" }
      : requestedToken === "other-user"
        ? { active: true, aud: [`${base}/mcp`], scope: "agentfox:control", sub: "bob" }
        : requestedToken === "no-subject"
          ? { active: true, resource: `${base}/mcp`, scope: "agentfox:control" }
          : requestedToken === "no-scope"
            ? { active: true, resource: `${base}/mcp`, scope: "openid", sub: "alice" }
            : requestedToken === "wrong-audience"
              ? { active: true, aud: ["https://other.example/mcp"], scope: "agentfox:control", sub: "alice" }
              : { active: false };
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(claims));
  });
});
await new Promise((resolve, reject) => {
  oauth.once("error", reject);
  oauth.listen(0, "127.0.0.1", resolve);
});
const daemon = spawn(agent, ["daemon"], {
  env: {
    ...process.env,
    AGENTFOX_BACKEND: "native-bidi-v2",
    AGENTFOX_ENGINE_BROWSER: browser,
    AGENTFOX_ENGINE_RENDER_MODE: "native-headless",
    AGENTFOX_HOST: "127.0.0.1",
    AGENTFOX_MCP_AUTHORIZATION_SERVER: "https://authorization.example.test/tenant",
    AGENTFOX_MCP_OAUTH_CA_FILE: certificate,
    AGENTFOX_MCP_OAUTH_CLIENT_ID: "agentfox-test-client",
    AGENTFOX_MCP_OAUTH_CLIENT_SECRET: "agentfox-test-secret",
    AGENTFOX_MCP_OAUTH_INTROSPECTION_URL: `https://127.0.0.1:${oauth.address().port}/introspect`,
    AGENTFOX_MCP_RESOURCE: `${base}/mcp`,
    AGENTFOX_PERSIST: "0",
    AGENTFOX_PORT: String(port),
    AGENTFOX_STATE_DIR: state,
    AGENTFOX_TOKEN: token,
  },
  stdio: ["ignore", "pipe", "pipe"],
});
let logs = "";
daemon.stdout.on("data", chunk => (logs += chunk));
daemon.stderr.on("data", chunk => (logs += chunk));

function message(method, params = {}, id = 1) {
  return {
    jsonrpc: "2.0",
    ...(id === null ? {} : { id }),
    method,
    params: {
      ...params,
      _meta: {
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { name: "agentfox-test", version: "1" },
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
      },
    },
  };
}

function headers(method, name, overrides = {}) {
  const values = {
    accept: "application/json, text/event-stream",
    authorization: `Bearer ${token}`,
    "content-type": "application/json",
    "mcp-method": method,
    "mcp-protocol-version": "2026-07-28",
    origin: base,
    ...(name === undefined ? {} : { "mcp-name": name }),
    ...overrides,
  };
  return Object.fromEntries(Object.entries(values).filter(([, value]) => value !== undefined));
}

async function post(body, requestHeaders, expectedStatus = 200) {
  const response = await fetch(`${base}/mcp`, {
    method: "POST",
    headers: requestHeaders,
    body: JSON.stringify(body),
  });
  const text = await response.text();
  const value = text ? JSON.parse(text) : null;
  assert.equal(response.status, expectedStatus, `unexpected MCP status for ${body.method}: ${text.slice(0, 512)}`);
  return { response, value };
}

async function postWithHost(body, requestHeaders, host, expectedStatus) {
  const encoded = Buffer.from(JSON.stringify(body));
  const status = await new Promise((resolve, reject) => {
    const request = httpRequest({
      hostname: "127.0.0.1", port, path: "/mcp", method: "POST",
      headers: { ...requestHeaders, host, "content-length": encoded.length },
    }, response => {
      response.resume();
      response.on("end", () => resolve(response.statusCode));
    });
    request.on("error", reject);
    request.end(encoded);
  });
  assert.equal(status, expectedStatus);
}

async function stdioLatest() {
  const env = { ...process.env, AGENTFOX_BACKEND: "native-bidi-v2", AGENTFOX_HOST: "127.0.0.1", AGENTFOX_PORT: String(port), AGENTFOX_STATE_DIR: state, AGENTFOX_TOKEN: token };
  const cli = (...args) => JSON.parse(execFileSync(agent, ["--json", ...args], { env, encoding: "utf8", timeout: 60_000 }));
  const local = cli("--session", "local-identity", "--account", "local-work", "session", "open");
  assert.equal(local.identity.account, "local-work");
  assert.equal(local.identity.profile, join(state, "restore", "local-work"));
  assert.equal(cli("identity", "list", "--active").identities[0].profile, local.identity.profile);
  const child = spawn(agent, ["mcp"], {
    env,
    stdio: ["pipe", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.on("data", chunk => (stderr += chunk));
  const lines = createInterface({ input: child.stdout });
  const replies = new Map();
  const progress = [];
  lines.on("line", line => {
    const value = JSON.parse(line);
    if (value.id !== undefined) replies.set(value.id, value);
    else if (value.method === "notifications/progress") progress.push(value.params);
  });
  const send = value => child.stdin.write(JSON.stringify(value) + "\n");
  const receive = async id => {
    const until = performance.now() + 10_000;
    while (!replies.has(id) && performance.now() < until && child.exitCode === null) {
      await new Promise(resolve => setTimeout(resolve, 10));
    }
    assert(replies.has(id), `stdio missing reply ${id}: ${stderr}`);
    return replies.get(id);
  };
  const call = async (id, name, arguments_) => {
    send(message("tools/call", { name, arguments: arguments_ }, id));
    return (await receive(id)).result;
  };
  send(message("server/discover", {}, 10));
  assert.equal((await receive(10)).result._meta["io.modelcontextprotocol/protocolVersion"], "2026-07-28");
  const isolated = await call(11, "browser.state", { session: "mcp-http", op: "events" });
  assert.equal(isolated.isError, true);
  assert.match(isolated.content[0].text, /does not exist/);
  const info = await call(12, "browser.state", { session: "local-identity", op: "session", action: "info" });
  assert.equal(info.structuredContent.session.profile, local.identity.profile);
  assert.equal((await call(13, "browser.state", { op: "identity", filter: "active" })).structuredContent.identities[0].profile, local.identity.profile);

  const run = message("tools/call", { name: "browser.run", arguments: { session: "local-identity", steps: [
    { view: "get", kind: "title" },
    { action: "eval", expression: "new Promise(resolve => setTimeout(resolve, 8000))" },
  ] } }, 21);
  run.params._meta.progressToken = "stdio-steps";
  send(run);
  const until = performance.now() + 3000;
  while (!progress.length && performance.now() < until) await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(progress[0]?.progressToken, "stdio-steps");
  assert.equal(progress[0]?.progress, 1);
  send(message("ping", {}, 22));
  assert.equal((await receive(22)).result._meta["io.modelcontextprotocol/serverInfo"].name, "agentfox");
  const cancelStart = performance.now();
  send(message("notifications/cancelled", { requestId: 21 }, null));
  assert.equal((await call(23, "browser.see", { session: "local-identity", view: "get", kind: "title" })).isError, false);
  assert(performance.now() - cancelStart < 1800, "stdio cancellation left browser work running");
  assert(!replies.has(21), "stdio must not respond to a cancelled call");

  assert.equal((await call(14, "browser.state", { session: "local-identity", op: "session", action: "close" })).isError, false);
  assert.equal((await call(15, "browser.state", { session: "local-profile", op: "session", action: "open", launch_options: { user_data_dir: join(state, "external-profile") } })).isError, false);
  assert.equal((await call(16, "browser.state", { session: "local-profile", op: "session", action: "info" })).structuredContent.session.profile, join(state, "external-profile"));
  assert.equal((await call(17, "browser.state", { session: "local-profile", op: "session", action: "close" })).isError, false);
  child.stdin.write("x".repeat(1_000_001) + "\n");
  for (let id = 24; id < 30; id++) send(message("ping", {}, id));
  child.stdin.end();
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, stderr);
  assert.equal(replies.get(null)?.error.code, -32600);
  for (let id = 24; id < 30; id++) assert(replies.has(id), `stdio EOF lost reply ${id}`);
  const retained = cli("identity", "list", "--inactive").identities;
  assert(retained.some(identity => identity.account === "local-work" && identity.profile === local.identity.profile));
  assert(retained.some(identity => identity.kind === "profile" && identity.profile === join(state, "external-profile")));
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

async function waitForDaemon() {
  for (let attempt = 0; attempt < 400; attempt++) {
    if (daemon.exitCode !== null) throw new Error(logs);
    try {
      const response = await fetch(`${base}/health`);
      if (response.ok) {
        const health = await response.json();
        assert.equal(health.backend, "native-bidi-v2");
        assert.equal(health.nativeSurfaceAvailable, true);
        assert.equal(health.surfaceGeneration, "native-contract-v3");
        assert.equal(health.nativeCommandCount, 61);
        assert.equal(health.mcpToolCount, 6);
        assert.equal(health.toolCount, 6);
        break;
      }
    } catch {}
    if (attempt === 399) throw new Error(`daemon health timeout: ${logs}`);
    await new Promise(resolve => setTimeout(resolve, 25));
  }

}

async function runHttpSmoke() {
  const metadataResponse = await fetch(`${base}/.well-known/oauth-protected-resource/mcp`);
  assert.equal(metadataResponse.status, 200);
  const metadata = await metadataResponse.json();
  assert.equal(metadata.resource, `${base}/mcp`);
  assert.deepEqual(metadata.authorization_servers, ["https://authorization.example.test/tenant"]);
  assert(metadata.scopes_supported.includes("agentfox:control"));

  const discover = message("server/discover");
  const missing = await post(discover, headers("server/discover", undefined, { authorization: undefined }), 401);
  assert.match(missing.response.headers.get("www-authenticate"), /^Bearer/);
  assert.match(missing.response.headers.get("www-authenticate"), /resource_metadata=/);
  await post(discover, headers("server/discover", undefined, { authorization: "Bearer wrong" }), 401);
  const insufficient = await post(discover, headers("server/discover", undefined, { authorization: "Bearer no-scope" }), 403);
  assert.match(insufficient.response.headers.get("www-authenticate"), /insufficient_scope/);
  await post(discover, headers("server/discover", undefined, { authorization: "Bearer wrong-audience" }), 401);
  await post(discover, headers("server/discover", undefined, { authorization: "Bearer no-subject" }), 401);
  await post(discover, headers("server/discover", undefined, { origin: "https://attacker.example" }), 403);
  await post(discover, headers("server/discover", undefined, { origin: `http://127.0.0.1:${port + 1}` }), 403);
  await postWithHost(discover, headers("server/discover"), "attacker.example", 403);
  await postWithHost(discover, headers("server/discover"), "127.0.0.1", 403);
  await postWithHost(discover, headers("server/discover"), `127.0.0.2:${port}`, 403);
  await post(discover, headers("server/discover", undefined, { origin: `${base}/path` }), 403);
  await post(discover, headers("server/discover", undefined, { origin: `https://127.0.0.1:${port}` }), 403);
  await post(discover, headers("server/discover", undefined, { "content-type": "text/plain" }), 400);
  await post(discover, headers("server/discover", undefined, { accept: "x-application/json, text/event-stream" }), 400);

  const initialized = await post(message("initialize", { protocolVersion: "2026-07-28" }, 0), headers("initialize"));
  assert.equal(initialized.value.result.agentfox.surfaceGeneration, "native-contract-v3");
  assert.equal(initialized.value.result.agentfox.mcpToolCount, 6);
  assert.equal(initialized.value.result.agentfox.toolCount, 6);
  assert.equal(initialized.value.result.agentfox.nativeCommandCount, 61);
  assert.equal(initialized.value.result.agentfox.nativeSurfaceAvailable, true);
  assert.equal(initialized.value.result.capabilities.tools.listChanged, false);
  assert.equal(initialized.value.result.capabilities.resources.listChanged, false);
  assert.equal(initialized.value.result.capabilities.resources.subscribe, false);
  assert.match(initialized.value.result.instructions, /agentfox:\/\/skill\/agentfox/);

  const discovered = await post(discover, headers("server/discover"));
  assert.equal(discovered.value.result._meta["io.modelcontextprotocol/protocolVersion"], "2026-07-28");
  assert.equal(discovered.value.result.capabilities.tools.listChanged, false);
  assert.equal(discovered.value.result.agentfox.parity.mcp, "browser.command");
  assert.equal(discovered.value.result.resultType, "complete");
  assert.equal(discovered.value.result.agentfox.mcpToolSchemas, undefined);
  assert.equal(discovered.value.result.ttlMs, 3_600_000);
  assert.equal(discovered.value.result.cacheScope, "public");
  assert(discovered.value.result.agentfox.nativeDaemonCommands.includes("network"));
  assert.equal(discovered.response.headers.get("mcp-session-id"), null);

  const tools = await post(message("tools/list", {}, 2), headers("tools/list"));
  assert.deepEqual(tools.value.result.tools.map(tool => tool.name), [
    "browser.act", "browser.see", "browser.state", "browser.run", "browser.vision", "browser.command",
  ]);
  assert.equal(tools.value.result.agentfox.nativeSurfaceAvailable, true);
  assert.equal(tools.value.result.agentfox.mcpToolCount, 6);
  assert.equal(tools.value.result.agentfox.toolCount, 6);
  assert.equal(tools.value.result.agentfox.nativeCommandCount, 61);
  const commandTool = tools.value.result.tools.find(tool => tool.name === "browser.command");
  assert.equal(commandTool.inputSchema.properties.command.enum.length, 61);
  const commands = commandTool.inputSchema.properties.command.enum;
  assert.equal(new Set(commands).size, 61);
  assert(commands.includes("network"));
  assert.equal(discovered.value.result.agentfox.surfaceGeneration, "native-contract-v3");
  assert.equal(discovered.value.result.agentfox.nativeCommandCount, 61);

  const resourceUri = "agentfox://skill/agentfox";
  const resources = await post(message("resources/list", {}, 20), headers("resources/list"));
  assert.equal(resources.value.result.resources[0].uri, resourceUri);
  const skill = await post(message("resources/read", {uri: resourceUri}, 21), headers("resources/read", resourceUri));
  assert.equal(skill.value.result.contents[0].uri, resourceUri);
  const skillIndex = JSON.parse(skill.value.result.contents[0].text);
  assert.equal(skillIndex.surface, "mcp");
  assert(skillIndex.sections.includes("state"));
  const stateSkillUri = `${resourceUri}/mcp/state`;
  const stateSkill = await post(message("resources/read", {uri: stateSkillUri}, 23), headers("resources/read", stateSkillUri));
  const statePage = JSON.parse(stateSkill.value.result.contents[0].text);
  assert.equal(statePage.section, "state");
  assert.match(statePage.text, /records\[\]\.bodies\.request/);
  const missingSkill = await post(message("resources/read", {uri: "agentfox://skill/missing"}, 22), headers("resources/read", "agentfox://skill/missing"));
  assert.equal(missingSkill.value.error.code, -32602);

  const openBody = message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "open", payload: { url: "about:blank", launch_options: { account: "work" } } },
  }, 3);
  const opened = await post(openBody, headers("tools/call", "browser.command"));
  assert.equal(opened.value.result.isError, false, JSON.stringify(opened.value));

  const bobHeaders = (method, name) => headers(method, name, { authorization: "Bearer other-user" });
  const bobEventAccess = await fetch(`${base}/v1/events?session=mcp-http`, {
    headers: { accept: "text/event-stream", authorization: "Bearer other-user" },
  });
  assert.equal(bobEventAccess.status, 404);
  const aliceEventAccess = await fetch(`${base}/v1/events?session=mcp-http`, {
    headers: { accept: "text/event-stream", authorization: `Bearer ${token}` },
  });
  assert.equal(aliceEventAccess.status, 200);
  await aliceEventAccess.body.cancel();
  const bobBeforeOpen = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "network", payload: { action: "status" } },
  }, 3), bobHeaders("tools/call", "browser.command"));
  assert.equal(bobBeforeOpen.value.result.isError, true);
  assert.match(bobBeforeOpen.value.result.content[0].text, /does not exist/);
  const bobEmpty = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "session" },
  }, 4), bobHeaders("tools/call", "browser.state"));
  assert.deepEqual(bobEmpty.value.result.structuredContent.sessions, []);
  const bobProfileEscape = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "escape", command: "open", payload: { url: "about:blank", launch_options: { user_data_dir: join(state, "profiles", "alice") } } },
  }, 5), bobHeaders("tools/call", "browser.command"));
  assert.equal(bobProfileEscape.value.result.isError, true);
  assert.match(bobProfileEscape.value.result.content[0].text, /explicit profile paths/);
  const bobOpened = await post(openBody, bobHeaders("tools/call", "browser.command"));
  assert.equal(bobOpened.value.result.isError, false);
  const sharedIdBody = message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "network", payload: { action: "status" } },
  }, 99);
  const [aliceSharedId, bobSharedId] = await Promise.all([
    post(sharedIdBody, headers("tools/call", "browser.command")),
    post(sharedIdBody, bobHeaders("tools/call", "browser.command")),
  ]);
  assert.equal(aliceSharedId.value.result.isError, false);
  assert.equal(bobSharedId.value.result.isError, false);
  const aliceSessions = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "session" },
  }, 6), headers("tools/call", "browser.state"));
  const bobSessions = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "session" },
  }, 6), bobHeaders("tools/call", "browser.state"));
  assert.equal(aliceSessions.value.result.structuredContent.sessions.length, 1);
  assert.equal(bobSessions.value.result.structuredContent.sessions.length, 1);
  const aliceProfile = aliceSessions.value.result.structuredContent.sessions[0].profile;
  const bobProfile = bobSessions.value.result.structuredContent.sessions[0].profile;
  assert.notEqual(aliceProfile, bobProfile);
  assert.equal(statSync(aliceProfile).mode & 0o777, 0o700);
  assert.equal(statSync(bobProfile).mode & 0o777, 0o700);
  assert.equal(opened.value.result.structuredContent.identity.account, "work");
  assert.equal(bobOpened.value.result.structuredContent.identity.account, "work");
  for (const [session, account] of [["mcp-http", "personal"], ["parallel", "work"]]) {
    const rejected = await post(message("tools/call", {
      name: "browser.state", arguments: { session, op: "session", action: "open", launch_options: { account } },
    }, 71), bobHeaders("tools/call", "browser.state"));
    assert.equal(rejected.value.result.isError, true);
    assert.match(rejected.value.result.content[0].text, /different account\/profile|profile in use/);
  }
  const bobIdentity = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "identity", filter: "active" },
  }, 72), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobIdentity.value.result.structuredContent.identities.length, 1);
  assert.equal(bobIdentity.value.result.structuredContent.identities[0].profile, bobProfile);
  const bobInfo = await post(message("tools/call", {
    name: "browser.state", arguments: { session: "mcp-http", op: "session", action: "info" },
  }, 73), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobInfo.value.result.structuredContent.session.profile, bobProfile);
  const bobAbsoluteOutput = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "screenshot", payload: { path: "/tmp/cross-user.png" } },
  }, 7), bobHeaders("tools/call", "browser.command"));
  assert.equal(bobAbsoluteOutput.value.result.isError, true);
  assert.match(bobAbsoluteOutput.value.result.content[0].text, /must be relative/);
  const bobRelativeOutput = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "screenshot", payload: { path: "shots/bob.png" } },
  }, 8), bobHeaders("tools/call", "browser.command"));
  assert.equal(bobRelativeOutput.value.result.isError, false);
  const bobOutputPath = bobRelativeOutput.value.result.structuredContent.path;
  const bobOwner = `oauth-${createHash("sha256").update("bob").digest("base64url")}`;
  assert(bobOutputPath.startsWith(join(state, "profiles", "users", bobOwner, "artifacts")));
  assert.equal(statSync(bobOutputPath).mode & 0o777, 0o600);
  const bobLogin = await post(message("tools/call", {
    name: "browser.state", arguments: { session: "mcp-http", op: "cookies", action: "import", cookies: [{
      name: "identity-test", value: "bob-persistent-login", domain: "example.test", path: "/", expiry: Math.floor(Date.now() / 1000) + 3600,
    }] },
  }, 80), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobLogin.value.result.isError, false, JSON.stringify(bobLogin.value));
  const aliceCookies = await post(message("tools/call", {
    name: "browser.state", arguments: { session: "mcp-http", op: "cookies", action: "list", include_sensitive: true },
  }, 80), headers("tools/call", "browser.state"));
  assert(!JSON.stringify(aliceCookies.value).includes("bob-persistent-login"));
  const bobClosed = await post(message("tools/call", {
    name: "browser.state", arguments: { session: "mcp-http", op: "session", action: "close" },
  }, 8), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobClosed.value.result.isError, false);
  assert.equal(bobClosed.value.result.structuredContent.profileRetained, true);
  const bobInactive = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "identity", filter: "inactive" },
  }, 81), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobInactive.value.result.structuredContent.identities[0].profile, bobProfile);
  const bobReopened = await post(message("tools/call", {
    name: "browser.state", arguments: { session: "new-task", op: "session", action: "open", launch_options: { account: "work" } },
  }, 82), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobReopened.value.result.isError, false);
  assert.equal(bobReopened.value.result.structuredContent.identity.profile, bobProfile);
  const bobRestoredCookies = await post(message("tools/call", {
    name: "browser.state", arguments: { session: "new-task", op: "cookies", action: "list", include_sensitive: true },
  }, 82), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobRestoredCookies.value.result.isError, false);
  assert(JSON.stringify(bobRestoredCookies.value).includes("bob-persistent-login"));
  const bobCloseAll = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "close-all" },
  }, 83), bobHeaders("tools/call", "browser.state"));
  assert.equal(bobCloseAll.value.result.isError, false);
  const aliceAfterBobClose = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "network", payload: { action: "status" } },
  }, 8), headers("tools/call", "browser.command"));
  assert.equal(aliceAfterBobClose.value.result.isError, false);

  const commandBody = message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "network", payload: { action: "status" } },
  }, 4);
  const commandResult = await post(commandBody, headers("tools/call", "browser.command"));
  const commandValue = JSON.parse(commandResult.value.result.content[0].text);
  assert.equal(commandValue.recording, false);
  assert.deepEqual(commandResult.value.result.structuredContent, commandValue);
  let invalidSessionId = 5;
  for (const session of [null, 42, false, {}, []]) {
    const rejected = await post(message("tools/call", {
      name: "browser.command",
      arguments: { session, command: "reload" },
    }, invalidSessionId++), headers("tools/call", "browser.command"));
    assert.equal(rejected.value.result.isError, true);
    assert.match(rejected.value.result.content[0].text, /session must be a string/);
  }

  const convenienceCalls = [
    ["browser.act", { action: "eval", expression: "document.body.innerHTML='<button id=save>Save</button>'; true" }],
    ["browser.see", { view: "find", kind: "text", query: "Save" }],
    ["browser.state", { op: "tabs" }],
    ["browser.run", { steps: [{ action: "eval", expression: "1+1" }, { action: "reload" }] }],
  ];
  let convenienceId = 20;
  for (const [name, arguments_] of convenienceCalls) {
    const outcome = await post(message("tools/call", { name, arguments: { session: "mcp-http", ...arguments_ } }, convenienceId++), headers("tools/call", name));
    assert.equal(outcome.value.result.isError, false, JSON.stringify(outcome.value));
    if (name === "browser.run") {
      assert.equal(outcome.value.result.structuredContent.steps.length, 2);
      assert(outcome.value.result.structuredContent.steps.every(step => !("content" in step) && !("structuredContent" in step)));
    }
  }
  const skillPage = await post(message("tools/call", {
    name: "browser.state", arguments: { op: "skill", action: "get", section: "core" },
  }, convenienceId++), headers("tools/call", "browser.state"));
  assert.equal(skillPage.value.result.isError, false);
  assert.equal(skillPage.value.result.structuredContent.surface, "mcp");
  assert.equal(skillPage.value.result.structuredContent.section, "core");
  assert.match(skillPage.value.result.structuredContent.text, /six MCP tools/);
  assert(!skillPage.value.result.structuredContent.text.includes("agentfox --session task open"));

  const temporaryShots = () => readdirSync(tmpdir()).filter(name => name.startsWith("agentfox-shot-")).sort();
  const shotsBefore = temporaryShots();
  const vision = await post(message("tools/call", {
    name: "browser.vision", arguments: { session: "mcp-http" },
  }, convenienceId++), headers("tools/call", "browser.vision"));
  assert.equal(vision.value.result.isError, false);
  assert.equal(vision.value.result.content[0].type, "image");
  assert.equal(vision.value.result.content[0].mimeType, "image/png");
  assert(vision.value.result.content[0].data.length > 100);
  assert.deepEqual(temporaryShots(), shotsBefore, "browser.vision leaked a temporary screenshot");

  const failedRun = await post(message("tools/call", {
    name: "browser.run",
    arguments: { session: "mcp-http", steps: [{ action: "eval", expression: "throw new Error('run failure')" }, { action: "reload" }] },
  }, convenienceId++), headers("tools/call", "browser.run"));
  assert.equal(failedRun.value.result.isError, true);
  // content carries a bounded failure summary; the full step list is in structuredContent.
  const failedRunSummary = JSON.parse(failedRun.value.result.content[0].text);
  assert.equal(failedRunSummary.failedStep, 0);
  assert.equal(typeof failedRunSummary.error?.code, "string");
  assert.match(failedRunSummary.error?.message ?? "", /run failure/);
  const failedRunValue = failedRun.value.result.structuredContent;
  assert.equal(failedRunValue.failedStep, 0);
  assert.equal(failedRunValue.steps.length, 1);
  assert(!("content" in failedRunValue.steps[0]) && !("structuredContent" in failedRunValue.steps[0]));

  const tabCreated = await post(message("tools/call", {
    name: "browser.command", arguments: { session: "mcp-http", command: "tab-new", payload: { label: "second" } },
  }, convenienceId++), headers("tools/call", "browser.command"));
  assert.equal(tabCreated.value.result.isError, false);
  const tabSwitched = await post(message("tools/call", {
    name: "browser.command", arguments: { session: "mcp-http", command: "tab-switch", payload: { target: "0" } },
  }, convenienceId++), headers("tools/call", "browser.command"));
  assert.equal(tabSwitched.value.result.isError, false, JSON.stringify(tabSwitched.value));

  const stateTool = async (id, args, requestHeaders = {}) => (await post(
    message("tools/call", { name: "browser.state", arguments: { session: "mcp-http", ...args } }, id),
    headers("tools/call", "browser.state", requestHeaders),
  )).value.result;
  const events = await stateTool(100, { op: "events", action: "read", after: "0", limit: 1 });
  assert.equal(events.isError, false);
  assert(events.structuredContent.streamId);
  assert(events.structuredContent.events.length <= 1);
  const reset = await stateTool(101, { op: "events", stream_id: "old-generation", after: "0" });
  assert.equal(reset.structuredContent.error.code, "event_stream_reset");
  const timed = await stateTool(102, { op: "events", action: "wait", wait_ms: 50, kinds: ["browser.notification"], origins: ["https://none.example"] });
  assert.equal(timed.structuredContent.timedOut, true);
  const otherOwner = await stateTool(103, { op: "events" }, { authorization: "Bearer other-user" });
  assert.equal(otherOwner.isError, true);
  assert.equal(otherOwner.structuredContent.error.code, "not_found");
  assert.equal((await stateTool(116, { op: "events", after: "1" })).structuredContent.error.code, "bad_request");

  const tab = await stateTool(104, { op: "tab-resource", action: "status" });
  assert.equal(tab.structuredContent.policy.frozen, false);
  assert.equal((await stateTool(105, { op: "tab-resource", action: "freeze" })).structuredContent.policy.frozen, true);
  assert.equal((await stateTool(106, { op: "tab-resource", action: "thaw" })).structuredContent.policy.frozen, false);

  // Discard a genuinely background tab by label, then recover its label and
  // active selection, even though the restored document is new.
  const background = await post(message("tools/call", {
    name: "browser.act", arguments: { session: "mcp-http", action: "tab-new", label: "discard-me", url: "data:text/html,<title>restored tab</title>" },
  }, 109), headers("tools/call", "browser.act"));
  assert.equal(background.value.result.isError, false, JSON.stringify(background.value));
  const prior = tabSwitched.value.result.structuredContent.tab.id;
  assert.equal((await stateTool(110, { op: "switch", target: prior })).isError, false);
  const discarded = await stateTool(111, { op: "tab-resource", action: "discard", target: "discard-me" });
  assert.equal(discarded.isError, false, JSON.stringify(discarded));
  const resource = discarded.structuredContent.resource;
  assert.equal((await stateTool(112, { op: "tab-resource", resource })).structuredContent.discarded, true);
  const outstanding = await stateTool(117, { op: "tab-resource", action: "list-discarded" });
  assert(outstanding.structuredContent.discarded.some(tab => tab.resource === resource && tab.label === "discard-me"));
  const restored = await stateTool(113, { op: "tab-resource", action: "restore", resource });
  assert.equal(restored.isError, false, JSON.stringify(restored));
  assert.equal(restored.structuredContent.context, restored.structuredContent.previousContext);
  assert.equal((await stateTool(118, { op: "tab-resource", resource })).structuredContent.error.code, "not_found");
  const tabs = await stateTool(114, { op: "tabs" });
  assert(tabs.structuredContent.tabs.some(entry => entry.id === restored.structuredContent.context && entry.active && entry.label === "discard-me"));
  assert.equal((await stateTool(115, { op: "switch", target: prior })).isError, false);

  const progressRun = message("tools/call", { name: "browser.run", arguments: { session: "mcp-http",
    steps: [{ view: "get", kind: "title" }, { view: "get", kind: "url" }],
  } }, 107);
  progressRun.params._meta.progressToken = 77;
  const stream = await fetch(`${base}/mcp`, {
    method: "POST", headers: headers("tools/call", "browser.run"), body: JSON.stringify(progressRun),
  });
  assert.match(stream.headers.get("content-type"), /^text\/event-stream/);
  const frames = (await stream.text()).split("\n").filter(line => line.startsWith("data: ")).map(line => JSON.parse(line.slice(6)));
  assert.deepEqual(frames.slice(0, -1).map(({ params }) => [params.progressToken, params.progress, params.total]), [[77, 1, 2], [77, 2, 2]]);
  assert.equal(frames.at(-1).result.isError, false);

  const longId = 90;
  const longCall = message("tools/call", {
    name: "browser.command",
    arguments: {
      session: "mcp-http",
      command: "eval",
      payload: { expression: "new Promise(resolve => setTimeout(() => resolve(7), 5000))" },
    },
  }, longId);
  const controller = new AbortController();
  const disconnectClient = { "agentfox-mcp-client": "smoke-disconnect-client" };
  const pendingCall = fetch(`${base}/mcp`, {
    method: "POST",
    headers: headers("tools/call", "browser.command", disconnectClient),
    body: JSON.stringify(longCall),
    signal: controller.signal,
  });
  await new Promise(resolve => setTimeout(resolve, 50));
  const duplicate = await post(longCall, headers("tools/call", "browser.command", disconnectClient), 400);
  assert.equal(duplicate.value.error.code, -32600);
  controller.abort();
  await assert.rejects(pendingCall, error => error?.name === "AbortError");
  const recoveryStarted = performance.now();
  const recovered = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "get", payload: { kind: "title" } },
  }, 91), headers("tools/call", "browser.command"));
  assert.equal(recovered.value.result.isError, false);
  assert(performance.now() - recoveryStarted < 1500, "cancelled browser work blocked session recovery");

  const lifecycleStart = await post(message("tools/call", {
    name: "browser.command",
    arguments: {
      session: "mcp-http", command: "network",
      payload: { action: "start", capture_bodies: true, max_entries: 32 },
    },
  }, 92), headers("tools/call", "browser.command"));
  assert.equal(lifecycleStart.value.result.isError, false, JSON.stringify(lifecycleStart.value));
  const lifecycleStatus = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "network", payload: { action: "status" } },
  }, 93), headers("tools/call", "browser.command"));
  assert.equal(JSON.parse(lifecycleStatus.value.result.content[0].text).recording, true);
  const lifecycleStop = await post(message("tools/call", {
    name: "browser.command",
    arguments: { session: "mcp-http", command: "network", payload: { action: "stop" } },
  }, 94), headers("tools/call", "browser.command"));
  assert.equal(lifecycleStop.value.result.isError, false);

  const mismatch = await post(commandBody, headers("tools/call", "browser.act"), 400);
  assert.equal(mismatch.value.error.code, -32020);
  const unsupported = await post(commandBody, headers("tools/call", "browser.command", {
    "mcp-protocol-version": "2099-01-01",
  }), 400);
  assert.equal(unsupported.value.error.code, -32022);
  assert(unsupported.value.error.data.supported.includes("2026-07-28"));

  const unknown = message("unknown/method", {}, 4);
  const unknownResponse = await post(unknown, headers("unknown/method"), 404);
  assert.equal(unknownResponse.value.error.code, -32601);

  const notifiedCall = { ...longCall, id: 108 };
  const clientHeaders = { "agentfox-mcp-client": "smoke-cancel-client" };
  const pendingNotificationCancelled = post(notifiedCall, headers("tools/call", "browser.command", clientHeaders));
  await new Promise(resolve => setTimeout(resolve, 100));
  const notification = message("notifications/cancelled", { requestId: 108 }, null);
  const rejected = await post(notification, headers("ping", undefined, clientHeaders), 400);
  assert.equal(rejected.value.error.code, -32020);
  await post(notification, headers("notifications/cancelled", undefined, {
    ...clientHeaders, authorization: "Bearer other-user",
  }), 202);
  await post(notification, headers("notifications/cancelled", undefined, {
    "agentfox-mcp-client": "another-client",
  }), 202);
  const activeDuplicate = await post(message("ping", {}, 108), headers("ping", undefined, clientHeaders), 400);
  assert.equal(activeDuplicate.value.id, null);
  assert.equal(activeDuplicate.value.error.code, -32600);
  const accepted = await post(notification, headers("notifications/cancelled", undefined, clientHeaders), 202);
  assert.equal(accepted.value, null);
  const cancelledAt = performance.now();
  const reused = await post(message("ping", {}, 108), headers("ping", undefined, clientHeaders));
  assert.equal(reused.value.result.resultType, "complete");
  const cancelled = (await pendingNotificationCancelled).value;
  assert.equal(cancelled.id, 108);
  assert.equal(cancelled.error.code, -32800);
  assert(performance.now() - cancelledAt < 1000, "explicit cancellation did not finish promptly");

  const getResponse = await fetch(`${base}/mcp`, { headers: { authorization: `Bearer ${token}` } });
  assert.equal(getResponse.status, 405);
  const deleteResponse = await fetch(`${base}/mcp`, { method: "DELETE", headers: { authorization: `Bearer ${token}` } });
  assert.equal(deleteResponse.status, 405);

  assert(introspections.some(entry => entry.token === token));
  assert(introspections.every(entry => entry.authorization === `Basic ${Buffer.from("agentfox-test-client:agentfox-test-secret").toString("base64")}`));

  const capabilitiesUnauthorized = await fetch(`${base}/capabilities`);
  assert.equal(capabilitiesUnauthorized.status, 401);
  const capabilities = await fetch(`${base}/capabilities`, { headers: { authorization: `Bearer ${token}` } });
  assert.equal(capabilities.status, 200);
  const capabilityManifest = await capabilities.json();
  assert.equal(capabilityManifest.parity.http, "POST /command");
  assert.equal(capabilityManifest.nativeSurfaceAvailable, true);
  assert.equal(capabilityManifest.toolCount, 6);
  assert.equal(capabilityManifest.mcpToolCount, 6);
  assert.equal(capabilityManifest.nativeCommandCount, 61);

  console.log(JSON.stringify({ authenticated: true, cancellation: true, externalOAuthIntrospection: true, headerValidation: true, hostOriginDefense: true, imageContent: true, multiUserIsolation: true, oauthMetadata: true, protocol: "2026-07-28", runErrors: true, statelessPost: true, tabIndex: true, tools: 6, commands: 61 }));
}

try {
  await waitForDaemon();
  if (scope !== "stdio") await runHttpSmoke();
  if (scope !== "http") {
    await stdioLatest();
    console.log(JSON.stringify({ stdio: true, protocol: "2026-07-28" }));
  }
} finally {
  if (daemon.exitCode === null) await stop();
  await new Promise(resolve => oauth.close(resolve));
  rmSync(state, { force: true, recursive: true });
}
