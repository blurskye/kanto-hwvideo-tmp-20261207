#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { chmodSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser, "usage: tests/inspect-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(browser), `browser does not exist: ${browser}`);
assert(existsSync(agent), `agent does not exist: ${agent}`);

const secrets = {
  auth: "AUTH_SECRET_9f31",
  body: "BODY_SECRET_d270",
  cookie: "COOKIE_SECRET_651a",
  password: "PASSWORD_SECRET_821c",
  shadow: "SHADOW_SECRET_5eb2",
  storage: "STORAGE_SECRET_b612",
  token: "TOKEN_SECRET_441d",
};
const environment = { ...process.env };
for (const name of [
  "AGENTFOX_CGROUP_CPU_PERCENT",
  "AGENTFOX_CGROUP_MEMORY_HIGH",
  "AGENTFOX_CGROUP_MEMORY_MAX",
  "AGENTFOX_CGROUP_PIDS_MAX",
  "AGENTFOX_CGROUP_ROOT",
]) {
  delete environment[name];
}
const root = mkdtempSync(join(tmpdir(), "agentfox-inspect-smoke-"));
chmodSync(root, 0o700);
const profile = join(root, "profile");
let server;
const children = new Set();
let observedAuthorization = null;

function run(arguments_, expectedCode = 0) {
  return new Promise((resolve, reject) => {
    const child = spawn(agent, arguments_, {
      env: environment,
      stdio: ["ignore", "pipe", "pipe"],
    });
    children.add(child);
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", chunk => (stdout += chunk));
    child.stderr.on("data", chunk => (stderr += chunk));
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`command timed out: ${arguments_.join(" ")}\n${stderr}`));
    }, 90_000);
    child.on("error", reject);
    child.on("close", code => {
      clearTimeout(timer);
      children.delete(child);
      assert.equal(code, expectedCode, stderr);
      resolve({ stderr, stdout });
    });
  });
}

function bodyFor(report, suffix) {
  return report.network.find(entry => entry.request.url?.includes(suffix));
}

function header(record, name) {
  return record.request.headers.find(item => item.name.toLowerCase() === name.toLowerCase());
}

try {
  server = createServer((request, response) => {
    if (request.url === "/setup") {
      response.writeHead(200, {
        "Cache-Control": "no-store",
        "Content-Type": "application/json",
      });
      response.end(JSON.stringify(secrets));
      return;
    }
    if (request.url === "/large") {
      response.writeHead(200, {
        "Cache-Control": "no-store",
        "Content-Type": "application/octet-stream",
      });
      response.end("L".repeat(1024 * 1024 + 17));
      return;
    }
    if (request.url === "/api") {
      observedAuthorization = request.headers.authorization;
      response.writeHead(200, {
        "Cache-Control": "no-store",
        "Content-Type": "application/json",
        "X-Fixture-Token": secrets.token,
      });
      response.end(JSON.stringify({ secret: secrets.body }));
      return;
    }
    response.writeHead(200, {
      "Cache-Control": "no-store",
      "Content-Type": "text/html; charset=utf-8",
    });
    response.end(`<!doctype html>
      <title>AgentFox native inspector fixture</title>
      <input id="password" name="password" type="password">
      <div id="shadow-host"></div>
      <script>
        window.fixtureReady = (async () => {
          const values = await fetch('/setup').then(response => response.json());
          document.cookie = 'agentfox_inspect_cookie=' + values.cookie + '; Max-Age=3600; Path=/; SameSite=Lax';
          localStorage.setItem('agentfox.inspect.storage', values.storage);
          document.querySelector('#password').value = values.password;
          const root = document.querySelector('#shadow-host').attachShadow({mode: 'closed'});
          const span = document.createElement('span');
          span.setAttribute('data-token', values.token);
          span.textContent = values.shadow;
          root.append(span);
          await fetch('/api', {headers: {Authorization: 'Bearer ' + values.auth}});
          await fetch('/large');
        })();
      </script>`);
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  const url = `http://127.0.0.1:${port}/page`;

  const defaultRun = await run([
    "bidi-inspect",
    browser,
    "--profile",
    profile,
    "--url",
    url,
  ]);
  const redacted = JSON.parse(defaultRun.stdout);
  assert.equal(redacted.includeSensitive, false);
  assert.equal(redacted.tcpListeners, 0);
  assert.equal(redacted.pipe, true);
  for (const secret of Object.values(secrets)) {
    assert(!defaultRun.stdout.includes(secret), `default inspection leaked ${secret}`);
    assert(!defaultRun.stderr.includes(secret), `default inspection error leaked ${secret}`);
  }
  assert.equal(redacted.localStorage["agentfox.inspect.storage"], "<redacted>");
  assert.equal(redacted.forms.find(form => form.id === "password").value, "<redacted>");
  assert.equal(
    redacted.cookies.find(cookie => cookie.name === "agentfox_inspect_cookie").value,
    "<redacted>"
  );
  const redactedApi = bodyFor(redacted, "/api");
  assert(redactedApi, "missing /api network capture");
  assert.equal(redactedApi.body.available, true);
  assert(redactedApi.body.size > 0);
  assert.equal(redactedApi.body.source, "network.getData");
  assert.match(redactedApi.body.sha1, /^[0-9a-f]{40}$/);
  assert.equal(redactedApi.body.value, "<redacted>");
  assert.equal(header(redactedApi, "authorization").value, "<redacted>");
  const redactedLarge = bodyFor(redacted, "/large");
  assert(redactedLarge, "missing /large network capture");
  assert.equal(redactedLarge.body.capturedBytes, 1024 * 1024);
  assert.equal(redactedLarge.body.truncated, true);
  assert.equal(redactedLarge.body.value, "<redacted>");
  const redactedDom = JSON.stringify(redacted.dom);
  assert(redactedDom.includes('"mode":"closed"'));
  assert(redactedDom.includes("data-token"));
  assert(redactedDom.includes('"localName":"span"'));

  const sensitiveRun = await run([
    "bidi-inspect",
    browser,
    "--profile",
    profile,
    "--url",
    url,
    "--include-sensitive",
  ]);
  const sensitive = JSON.parse(sensitiveRun.stdout);
  assert.equal(sensitive.includeSensitive, true);
  assert.equal(sensitive.tcpListeners, 0);
  assert.equal(
    sensitive.cookies.find(cookie => cookie.name === "agentfox_inspect_cookie").value,
    secrets.cookie
  );
  assert.equal(sensitive.localStorage["agentfox.inspect.storage"], secrets.storage);
  assert.equal(
    sensitive.forms.find(form => form.id === "password").value,
    secrets.password
  );
  const sensitiveApi = bodyFor(sensitive, "/api");
  assert(sensitiveApi, "missing sensitive /api network capture");
  assert.equal(header(sensitiveApi, "authorization").value, `Bearer ${secrets.auth}`);
  assert.equal(JSON.parse(sensitiveApi.body.value).secret, secrets.body);
  const sensitiveDom = JSON.stringify(sensitive.dom);
  assert(sensitiveDom.includes(secrets.shadow));
  assert(sensitiveDom.includes(secrets.token));
  assert.equal(observedAuthorization, `Bearer ${secrets.auth}`);

  const standardRaw = JSON.parse(
    (
      await run([
        "bidi-raw",
        browser,
        "--method",
        "browsingContext.getTree",
        "--params",
        "{}",
      ])
    ).stdout
  );
  assert.equal(standardRaw.explicitSensitiveAccess, true);
  assert.equal(standardRaw.tcpListeners, 0);
  assert.equal(standardRaw.result.contexts[0].context, standardRaw.context);

  const vendorRaw = JSON.parse(
    (
      await run([
        "bidi-raw",
        browser,
        "--method",
        "agentfox:resource.getPolicy",
        "--params",
        '{"context":"$context"}',
      ])
    ).stdout
  );
  assert.equal(vendorRaw.result.context, vendorRaw.context);
  assert.equal(vendorRaw.result.policy.frozen, false);
  assert.equal(vendorRaw.tcpListeners, 0);

  const invalidParams = await run(
    [
      "bidi-raw",
      browser,
      "--method",
      "browsingContext.getTree",
      "--params",
      "[]",
    ],
    1
  );
  assert.match(invalidParams.stderr, /params must be a JSON object/);
  const invalidPlaceholder = await run(
    [
      "bidi-raw",
      browser,
      "--method",
      "agentfox:resource.getPolicy",
      "--params",
      '{"context":"prefix-$context"}',
    ],
    1
  );
  assert.match(invalidPlaceholder.stderr, /complete JSON string value/);

  console.log(
    JSON.stringify({
      closedShadowRoot: true,
      defaultRedaction: true,
      explicitSensitiveAccess: true,
      nativeResponseBody: true,
      raw: { standard: true, vendor: true },
      tcpListeners: 0,
    })
  );
} finally {
  for (const child of children) child.kill("SIGKILL");
  if (server) await new Promise(resolve => server.close(resolve));
  rmSync(root, { force: true, recursive: true });
}
