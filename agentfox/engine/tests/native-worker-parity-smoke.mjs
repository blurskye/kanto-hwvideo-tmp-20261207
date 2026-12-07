import { execFile as execFileCallback, spawn } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const browser = process.argv[2];
if (!browser) {
  throw new Error("usage: node native-worker-parity-smoke.mjs /path/to/agentfox-engine/agentfox");
}

const token = `${process.pid}-${Date.now()}`;
const routes = new Map([
  [
    "/",
    [
      "<!doctype html><meta charset=utf-8><title>AgentFox worker parity</title>",
      "<body>worker parity fixture</body>",
    ].join(""),
  ],
  [
    "/top-worker.js",
    `globalThis.agentFoxKind = "top";
     globalThis.agentFoxValue = 10;
     const run = new URL(location.href).searchParams.get("run");
     globalThis.agentFoxNestedWorker = new Worker("/nested-worker.js?run=" + encodeURIComponent(run));
     agentFoxNestedWorker.onmessage = event => postMessage(event.data);
     setTimeout(() => agentFoxNestedWorker.terminate(), 60_000);
     onmessage = event => {
       if (event.data === "stop-nested") agentFoxNestedWorker.terminate();
     };`,
  ],
  [
    "/nested-worker.js",
    `globalThis.agentFoxKind = "nested";
     globalThis.agentFoxValue = 20;
     postMessage("nested-ready");
     onmessage = () => {};`,
  ],
  [
    "/shared-worker.js",
    `globalThis.agentFoxKind = "shared";
     globalThis.agentFoxValue = 30;
     onconnect = event => {
       const port = event.ports[0];
       port.start();
       port.postMessage("shared-ready");
     };
     setTimeout(close, 60_000);`,
  ],
  [
    "/service-worker.js",
    `globalThis.agentFoxKind = "service";
     globalThis.agentFoxValue = 40;
     let releaseHold;
     const hold = new Promise(resolve => { releaseHold = resolve; });
     setTimeout(releaseHold, 60_000);
     globalThis.agentFoxRelease = () => releaseHold();
     addEventListener("install", event => event.waitUntil(skipWaiting()));
     addEventListener("activate", event => event.waitUntil(clients.claim()));
     addEventListener("message", event => {
       if (event.data === "hold") {
         event.waitUntil(hold);
         event.source?.postMessage("service-ready");
       }
     });`,
  ],
]);

const server = createServer((request, response) => {
  const path = new URL(request.url, "http://fixture.invalid").pathname;
  const body = routes.get(path);
  if (body === undefined) {
    response.writeHead(404, { "content-type": "text/plain" });
    response.end("not found");
    return;
  }
  response.writeHead(200, {
    "cache-control": "no-store",
    "content-type": path.endsWith(".js")
      ? "text/javascript; charset=utf-8"
      : "text/html; charset=utf-8",
    "service-worker-allowed": "/",
  });
  response.end(body);
});
await new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(0, "127.0.0.1", resolve);
});
const address = server.address();
const origin = `http://127.0.0.1:${address.port}`;

const profile = await mkdtemp(join(tmpdir(), "agentfox-native-workers-"));
await writeFile(
  join(profile, "user.js"),
  'user_pref("browser.shell.checkDefaultBrowser", false);\n' +
    'user_pref("browser.startup.page", 0);\n'
);
const child = spawn(
  browser,
  [
    "--no-remote",
    "--headless",
    "--profile",
    profile,
    "--webdriver-bidi-pipe",
    "about:blank",
  ],
  {
    env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" },
    stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
  }
);

let stderr = "";
child.stderr.setEncoding("utf8");
child.stderr.on("data", chunk => (stderr += chunk));
let nextId = 0;
let pending = Buffer.alloc(0);
const waiters = new Map();
child.stdio[4].on("data", chunk => {
  pending = Buffer.concat([pending, chunk]);
  while (true) {
    const end = pending.indexOf(0);
    if (end < 0) {
      return;
    }
    const packet = JSON.parse(pending.subarray(0, end).toString("utf8"));
    pending = pending.subarray(end + 1);
    const waiter = waiters.get(packet.id);
    if (waiter) {
      waiters.delete(packet.id);
      waiter(packet);
    }
  }
});

function call(method, params = {}, timeout = 20_000) {
  const id = ++nextId;
  child.stdio[3].write(`${JSON.stringify({ id, method, params })}\0`);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      waiters.delete(id);
      reject(new Error(`timeout waiting for ${method}\n${stderr}`));
    }, timeout);
    waiters.set(id, packet => {
      clearTimeout(timer);
      if (packet.type === "error") {
        const error = new Error(`${packet.error}: ${packet.message}`);
        error.bidi = packet;
        reject(error);
      } else {
        resolve(packet.result);
      }
    });
  });
}

function assert(condition, message) {
  if (!condition) {
    throw new Error(message);
  }
}

async function expectError(method, params, expected) {
  try {
    await call(method, params);
  } catch (error) {
    if (error.bidi?.error === expected) {
      return;
    }
    throw error;
  }
  throw new Error(`${method} unexpectedly succeeded`);
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const evaluate = (
  target,
  expression,
  resultOwnership = "none",
  awaitPromise = true
) =>
  call("script.evaluate", {
    expression,
    target,
    awaitPromise,
    resultOwnership,
  });
const callFunction = (
  target,
  functionDeclaration,
  args = [],
  resultOwnership = "none",
  thisParameter = null,
  awaitPromise = true
) => {
  const params = {
    functionDeclaration,
    arguments: args,
    target,
    awaitPromise,
    resultOwnership,
  };
  if (thisParameter !== null) {
    params.this = thisParameter;
  }
  return call("script.callFunction", params);
};

async function processTree(root) {
  const result = [];
  const pendingPids = [root];
  while (pendingPids.length > 0) {
    const pid = pendingPids.pop();
    if (result.includes(pid)) {
      continue;
    }
    result.push(pid);
    const children = await readFile(`/proc/${pid}/task/${pid}/children`, "utf8")
      .then(value => value.trim().split(/\s+/).filter(Boolean).map(Number))
      .catch(() => []);
    pendingPids.push(...children);
  }
  return result;
}

async function waitForRealm(path, type, present, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const { realms } = await call("script.getRealms");
    const matches = realms.filter(
      realm => realm.type === type && realm.origin.includes(`${path}?run=${token}`)
    );
    if ((matches.length > 0) === present) {
      return matches[0] ?? null;
    }
    await sleep(50);
  }
  throw new Error(`${type} ${path} did not become ${present ? "visible" : "absent"}`);
}

async function exerciseWorker(realm, kind, value) {
  const target = { realm: realm.realm };
  const direct = await evaluate(target, "agentFoxKind");
  assert(direct.result.value === kind, `${kind} worker evaluation failed`);

  const called = await callFunction(
    target,
    "value => value + 2",
    [{ type: "number", value }]
  );
  assert(called.result.value === value + 2, `${kind} worker call failed`);

  const resolved = await evaluate(
    target,
    "Promise.resolve(agentFoxValue + 2)"
  );
  assert(resolved.result.value === value + 2, `${kind} worker Promise failed`);

  const rejected = await evaluate(
    target,
    `Promise.reject(new Error("expected ${kind} rejection"))`
  );
  assert(
    rejected.type === "exception" &&
      rejected.exceptionDetails.text.includes(`expected ${kind} rejection`),
    `${kind} worker rejection was not serialized`
  );
  const recovered = await evaluate(target, "agentFoxValue");
  assert(recovered.result.value === value, `${kind} worker did not recover`);

  const object = await evaluate(
    target,
    "({kind: agentFoxKind, value: agentFoxValue})",
    "root"
  );
  const handle = object.result.handle;
  assert(handle, `${kind} worker did not retain an object`);
  const reused = await callFunction(
    target,
    "value => value.kind + ':' + value.value",
    [{ handle }]
  );
  assert(
    reused.result.value === `${kind}:${value}`,
    `${kind} worker handle could not be reused`
  );
  await call("script.disown", { handles: [handle], target });
  await expectError(
    "script.callFunction",
    {
      functionDeclaration: "value => value.kind",
      arguments: [{ handle }],
      target,
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such handle"
  );
}

async function expectStale(realm) {
  await expectError(
    "script.evaluate",
    {
      expression: "agentFoxKind",
      target: { realm: realm.realm },
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such frame"
  );
}

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const context = (await call("browsingContext.getTree")).contexts[0]?.context;
  assert(context, "initial browsing context is missing");
  await call("browsingContext.navigate", {
    context,
    url: `${origin}/`,
    wait: "complete",
  });
  const windowTarget = { context };

  const nestedReady = await evaluate(
    windowTarget,
    `(() => {
      globalThis.agentFoxTopWorker = new Worker("/top-worker.js?run=${token}");
      return new Promise(resolve => {
        agentFoxTopWorker.onmessage = event => resolve(event.data);
      });
    })()`
  );
  assert(nestedReady.result.value === "nested-ready", "nested worker did not start");
  const top = await waitForRealm("/top-worker.js", "dedicated-worker", true);
  const nested = await waitForRealm(
    "/nested-worker.js",
    "dedicated-worker",
    true
  );
  assert(top.realm !== nested.realm, "nested realm resolved to its parent");
  await exerciseWorker(nested, "nested", 20);
  await evaluate({ realm: top.realm }, "agentFoxNestedWorker.terminate(); true");
  await waitForRealm("/nested-worker.js", "dedicated-worker", false);
  await expectStale(nested);
  await evaluate(windowTarget, "agentFoxTopWorker.terminate(); true");
  await waitForRealm("/top-worker.js", "dedicated-worker", false);

  const sharedReady = await evaluate(
    windowTarget,
    `(() => {
      globalThis.agentFoxSharedWorker = new SharedWorker("/shared-worker.js?run=${token}");
      agentFoxSharedWorker.port.start();
      return new Promise(resolve => {
        agentFoxSharedWorker.port.onmessage = event => resolve(event.data);
      });
    })()`
  );
  assert(sharedReady.result.value === "shared-ready", "shared worker did not start");
  const shared = await waitForRealm("/shared-worker.js", "shared-worker", true);
  await exerciseWorker(shared, "shared", 30);
  await evaluate({ realm: shared.realm }, "close(); true");
  await waitForRealm("/shared-worker.js", "shared-worker", false);
  await expectStale(shared);

  const serviceReady = await evaluate(
    windowTarget,
    `(async () => {
      globalThis.agentFoxServiceRegistration = await navigator.serviceWorker.register(
        "/service-worker.js?run=${token}",
        {scope: "/"}
      );
      await navigator.serviceWorker.ready;
      const ready = new Promise(resolve => {
        navigator.serviceWorker.addEventListener(
          "message",
          event => resolve(event.data),
          {once: true}
        );
      });
      agentFoxServiceRegistration.active.postMessage("hold");
      return ready;
    })()`
  );
  assert(serviceReady.result.value === "service-ready", "service worker did not start");
  const service = await waitForRealm(
    "/service-worker.js",
    "service-worker",
    true
  );
  await exerciseWorker(service, "service", 40);
  const unregistered = await evaluate(
    windowTarget,
    "agentFoxServiceRegistration.unregister()"
  );
  assert(unregistered.result.value === true, "service worker did not unregister");
  await evaluate({ realm: service.realm }, "agentFoxRelease(); true");
  await call("browsingContext.navigate", {
    context,
    url: "about:blank",
    wait: "complete",
  });
  await waitForRealm(
    "/service-worker.js",
    "service-worker",
    false,
    45_000
  );
  await expectStale(service);

  const browserPids = await processTree(child.pid);
  for (const pid of browserPids) {
    const name = await readFile(`/proc/${pid}/comm`, "utf8").catch(() => "");
    assert(
      !/(node|python|geckodriver|marionette|playwright|juggler)/i.test(name),
      `browser spawned forbidden runtime ${name.trim()} (${pid})`
    );
    const { stdout: listeners } = await execFile("lsof", [
      "-nP",
      "-a",
      "-p",
      String(pid),
      "-iTCP",
      "-sTCP:LISTEN",
    ]).catch(error => ({ stdout: error.stdout ?? "" }));
    assert(!listeners.trim(), `browser process ${pid} opened a TCP listener:\n${listeners}`);
  }
  assert(
    !/(AddressSanitizer|Assertion failure|MOZ_CRASH)/.test(stderr),
    `native worker lifecycle diagnostics failed:\n${stderr}`
  );

  await call("browser.close");
  const exitDeadline = Date.now() + 5_000;
  while (child.exitCode === null && Date.now() < exitDeadline) {
    await sleep(25);
  }
  assert(child.exitCode !== null, "browser did not exit after browser.close");
  for (const pid of browserPids) {
    const alive = await readFile(`/proc/${pid}/stat`).then(
      () => true,
      () => false
    );
    assert(!alive, `browser process ${pid} leaked after browser.close`);
  }

  console.log(
    JSON.stringify({
      forbiddenRuntimeDescendants: 0,
      nested: {
        disown: true,
        execution: true,
        handles: true,
        lifecycle: true,
        promises: true,
      },
      service: {
        disown: true,
        execution: true,
        handles: true,
        lifecycle: true,
        promises: true,
      },
      shared: {
        disown: true,
        execution: true,
        handles: true,
        lifecycle: true,
        promises: true,
      },
      processLeaks: 0,
      tcpListeners: 0,
    })
  );
} finally {
  child.stdio[3].end();
  await Promise.race([
    new Promise(resolve => child.once("exit", resolve)),
    sleep(5_000),
  ]);
  if (child.exitCode === null) {
    child.kill("SIGKILL");
  }
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  await rm(profile, { recursive: true, force: true });
}
