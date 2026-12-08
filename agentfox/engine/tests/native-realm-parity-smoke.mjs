import { execFile as execFileCallback, spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const browser = process.argv[2];
if (!browser) {
  throw new Error("usage: node native-realm-parity-smoke.mjs /path/to/agentfox-engine/agentfox");
}

const profile = await mkdtemp(join(tmpdir(), "agentfox-native-realm-"));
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
    // Enables the fixed-purpose native probe below; never attach a debugger.
    env: { ...process.env, AGENTFOX_DEBUG_ACCESS: "1", MOZ_CRASHREPORTER_DISABLE: "1" },
    stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
  }
);

let stderr = "";
child.stderr.setEncoding("utf8");
child.stderr.on("data", chunk => (stderr += chunk));
let nextId = 0;
let pending = Buffer.alloc(0);
const waiters = new Map();
const messages = [];
child.stdio[4].on("data", chunk => {
  pending = Buffer.concat([pending, chunk]);
  while (true) {
    const end = pending.indexOf(0);
    if (end < 0) {
      return;
    }
    const packet = JSON.parse(pending.subarray(0, end).toString("utf8"));
    pending = pending.subarray(end + 1);
    if (packet.method === "script.message") {
      messages.push(packet.params);
    }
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
      return error.bidi;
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

async function waitForWorker(context, present, timeout = 10_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const realms = await call("script.getRealms", { context });
    const worker = realms.realms.find(
      realm => realm.type === "dedicated-worker"
    );
    if (Boolean(worker) === present) {
      return worker ?? null;
    }
    await sleep(50);
  }
  throw new Error(`dedicated worker did not become ${present ? "visible" : "absent"}`);
}

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const context = (await call("browsingContext.getTree")).contexts[0]?.context;
  assert(context, "initial browsing context is missing");
  const target = { context };

  const object = await evaluate(target, "({answer: 41})", "root");
  const objectHandle = object.result.handle;
  assert(object.type === "success" && objectHandle, "object handle was not created");
  const objectCall = await callFunction(
    target,
    "value => value.answer + 1",
    [{ handle: objectHandle }]
  );
  assert(objectCall.result.value === 42, "object handle could not be reused");
  const thisCall = await callFunction(
    { realm: object.realm },
    "function() { return this.answer + 1; }",
    [],
    "none",
    { handle: objectHandle }
  );
  assert(thisCall.result.value === 42, "object handle failed as this parameter");

  const node = await evaluate(target, "document.body", "root");
  const nodeHandle = node.result.handle;
  assert(
    node.result.type === "node" && nodeHandle && node.result.sharedId,
    "DOM node ownership was not retained"
  );
  const nodeCall = await callFunction(
    target,
    "node => { node.dataset.agentfox = 'retained'; return node.dataset.agentfox; }",
    [{ handle: nodeHandle }]
  );
  assert(nodeCall.result.value === "retained", "DOM node handle was not live");

  await expectError(
    "script.callFunction",
    {
      functionDeclaration: "value => value.answer",
      arguments: [{ handle: objectHandle }],
      target: { context, sandbox: "other" },
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such handle"
  );

  const disowned = await evaluate(target, "({disown: true})", "root");
  await call("script.disown", {
    handles: [disowned.result.handle],
    target,
  });
  await expectError(
    "script.callFunction",
    {
      functionDeclaration: "value => value.disown",
      arguments: [{ handle: disowned.result.handle }],
      target,
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such handle"
  );

  const sandboxA1 = await evaluate(
    { context, sandbox: "a" },
    "globalThis.agentFoxCount = (globalThis.agentFoxCount ?? 0) + 1"
  );
  const sandboxA2 = await evaluate(
    { context, sandbox: "a" },
    "globalThis.agentFoxCount = (globalThis.agentFoxCount ?? 0) + 1"
  );
  const sandboxB = await evaluate(
    { context, sandbox: "b" },
    "typeof globalThis.agentFoxCount"
  );
  const sandboxDOM = await evaluate(
    { context, sandbox: "a" },
    "document.body.dataset.agentfox"
  );
  assert(
    sandboxA1.realm === sandboxA2.realm &&
      sandboxA1.result.value === 1 &&
      sandboxA2.result.value === 2,
    "named sandbox was not reused"
  );
  assert(
    sandboxB.realm !== sandboxA1.realm && sandboxB.result.value === "undefined",
    "named sandboxes were not isolated"
  );
  assert(
    sandboxDOM.result.value === "retained",
    "sandbox could not access its window realm"
  );

  const framesReady = await evaluate(
    target,
    `new Promise(resolve => {
      const source = '<script>globalThis.agentFoxFrameValue = 42;<\\/script>';
      const same = document.createElement('iframe');
      const cross = document.createElement('iframe');
      same.id = 'same';
      cross.id = 'cross';
      same.srcdoc = source;
      cross.src = 'data:text/html,' + encodeURIComponent(source);
      let loaded = 0;
      for (const frame of [same, cross]) {
        frame.onload = () => { if (++loaded === 2) resolve(true); };
        document.body.append(frame);
      }
    })`
  );
  assert(framesReady.result.value === true, "frame fixtures did not load");
  const crossOrigin = await evaluate(
    target,
    `(() => {
      try { return document.querySelector('#cross').contentWindow.agentFoxFrameValue; }
      catch (error) { return error.name; }
    })()`
  );
  assert(crossOrigin.result.value === "SecurityError", "cross-origin frame was not isolated");

  const tree = await call("browsingContext.getTree", {
    root: context,
    maxDepth: 2,
  });
  const children = tree.contexts[0]?.children ?? [];
  assert(children.length === 2, `expected two child frames, got ${children.length}`);
  for (const frame of children) {
    const frameTarget = { context: frame.context };
    const frameValue = await evaluate(frameTarget, "agentFoxFrameValue");
    assert(frameValue.result.value === 42, `frame evaluation failed for ${frame.url}`);
    const frameObject = await evaluate(
      frameTarget,
      "({value: agentFoxFrameValue})",
      "root"
    );
    const frameCall = await callFunction(
      frameTarget,
      "value => value.value",
      [{ handle: frameObject.result.handle }]
    );
    assert(frameCall.result.value === 42, `frame handle failed for ${frame.url}`);
    await expectError(
      "script.callFunction",
      {
        functionDeclaration: "value => value.answer",
        arguments: [{ handle: objectHandle }],
        target: frameTarget,
        awaitPromise: true,
        resultOwnership: "none",
      },
      "no such handle"
    );
  }

  const resolved = await evaluate(target, "Promise.resolve(42)");
  const rejected = await evaluate(
    target,
    "Promise.reject(new Error('expected rejection'))"
  );
  assert(resolved.result.value === 42, "window Promise did not resolve");
  assert(
    rejected.type === "exception" &&
      rejected.exceptionDetails.text.includes("expected rejection"),
    "window Promise rejection was not serialized"
  );

  const workerReady = await evaluate(
    target,
    `(() => {
      const source = 'globalThis.answer = 41; onmessage = event => postMessage(event.data + 1);';
      globalThis.agentFoxRealmWorker = new Worker(
        URL.createObjectURL(new Blob([source], {type: 'text/javascript'}))
      );
      return new Promise(resolve => {
        agentFoxRealmWorker.onmessage = event => resolve(event.data);
        agentFoxRealmWorker.postMessage(1);
      });
    })()`
  );
  assert(workerReady.result.value === 2, "dedicated worker did not start");
  const worker = await waitForWorker(context, true);
  assert(worker.owners.includes(object.realm), "worker owner realm was not reported");

  const workerObject = await evaluate(
    { realm: worker.realm },
    "({answer})",
    "root"
  );
  const workerHandle = workerObject.result.handle;
  const workerCall = await callFunction(
    { realm: worker.realm },
    "value => value.answer + 1",
    [{ handle: workerHandle }]
  );
  const workerThisCall = await callFunction(
    { realm: worker.realm },
    "function() { return this.answer + 1; }",
    [],
    "none",
    { handle: workerHandle }
  );
  const workerPromise = await evaluate(
    { realm: worker.realm },
    "Promise.resolve(answer + 1)"
  );
  assert(workerCall.result.value === 42, "worker handle call failed");
  assert(
    workerThisCall.result.value === 42,
    "worker handle failed as this parameter"
  );
  assert(workerPromise.result.value === 42, "worker Promise bridge failed");
  const workerRejection = await evaluate(
    { realm: worker.realm },
    "Promise.reject(new Error('expected worker rejection'))"
  );
  assert(
    workerRejection.type === "exception" &&
      workerRejection.exceptionDetails.text.includes("expected worker rejection"),
    "worker Promise rejection was not serialized"
  );
  await call("script.disown", {
    handles: [workerHandle],
    target: { realm: worker.realm },
  });
  await expectError(
    "script.callFunction",
    {
      functionDeclaration: "value => value.answer",
      arguments: [{ handle: workerHandle }],
      target: { realm: worker.realm },
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such handle"
  );

  await evaluate(target, "agentFoxRealmWorker.terminate(); true");
  await waitForWorker(context, false);
  await expectError(
    "script.evaluate",
    {
      expression: "answer",
      target: { realm: worker.realm },
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such frame"
  );

  let staleWorkerHandle = null;
  for (let cycle = 0; cycle < 25; cycle++) {
    const started = await evaluate(
      target,
      `(() => {
        const source = 'globalThis.cycle = ${cycle}; onmessage = () => postMessage(cycle);';
        globalThis.agentFoxStressWorker = new Worker(
          URL.createObjectURL(new Blob([source], {type: 'text/javascript'}))
        );
        return new Promise(resolve => {
          agentFoxStressWorker.onmessage = event => resolve(event.data);
          agentFoxStressWorker.postMessage(null);
        });
      })()`
    );
    assert(started.result.value === cycle, `worker cycle ${cycle} did not start`);
    const cycleWorker = await waitForWorker(context, true);
    const cycleTarget = { realm: cycleWorker.realm };
    const cycleObject = await evaluate(cycleTarget, "({cycle})", "root");
    const cycleValue = await callFunction(
      cycleTarget,
      "value => Promise.resolve(value.cycle)",
      [{ handle: cycleObject.result.handle }]
    );
    assert(
      cycleValue.result.value === cycle,
      `worker cycle ${cycle} returned the wrong value`
    );
    if (staleWorkerHandle !== null) {
      await expectError(
        "script.callFunction",
        {
          functionDeclaration: "value => value.cycle",
          arguments: [{ handle: staleWorkerHandle }],
          target: cycleTarget,
          awaitPromise: true,
          resultOwnership: "none",
        },
        "no such handle"
      );
    }
    const retainedUntilTermination = await evaluate(
      cycleTarget,
      "({retained: cycle})",
      "root"
    );
    staleWorkerHandle = retainedUntilTermination.result.handle;
    await call("script.disown", {
      handles: [cycleObject.result.handle],
      target: cycleTarget,
    });
    await evaluate(target, "agentFoxStressWorker.terminate(); true");
    await waitForWorker(context, false);
  }

  const raceStarted = await evaluate(
    target,
    `(() => {
      const source = 'globalThis.ready = true; onmessage = () => postMessage(true);';
      globalThis.agentFoxRaceWorker = new Worker(
        URL.createObjectURL(new Blob([source], {type: 'text/javascript'}))
      );
      return new Promise(resolve => {
        agentFoxRaceWorker.onmessage = event => resolve(event.data);
        agentFoxRaceWorker.postMessage(null);
      });
    })()`
  );
  assert(raceStarted.result.value === true, "termination-race worker did not start");
  const raceWorker = await waitForWorker(context, true);
  const pendingWorkerPromise = evaluate(
    { realm: raceWorker.realm },
    "new Promise(resolve => setTimeout(() => resolve(42), 10000))"
  );
  await sleep(50);
  await evaluate(target, "agentFoxRaceWorker.terminate(); true");
  try {
    await pendingWorkerPromise;
    throw new Error("terminated worker Promise unexpectedly resolved");
  } catch (error) {
    assert(
      error.bidi?.error === "no such frame",
      `unexpected terminated worker error: ${error}`
    );
  }
  await waitForWorker(context, false);

  const sandbox = { context, sandbox: "no-debugger-probe" };
  const channel = { type: "channel", value: { channel: "no-debugger-probe" } };
  await call("session.subscribe", { events: ["script.message"] });
  const preload = await call("script.addPreloadScript", {
    sandbox: sandbox.sandbox,
    contexts: [context],
    arguments: [channel],
    functionDeclaration: `emit => {
      globalThis.preloaded = true;
      emit(new Error("preload").stack);
    }`,
  });

  const oldSandboxRealm = sandboxA1.realm;
  await call("browsingContext.navigate", {
    context,
    url: "data:text/html,navigated",
    wait: "complete",
  });
  await expectError(
    "script.callFunction",
    {
      functionDeclaration: "node => node.nodeName",
      arguments: [{ handle: nodeHandle }],
      target,
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such handle"
  );
  await expectError(
    "script.evaluate",
    {
      expression: "globalThis.agentFoxCount",
      target: { realm: oldSandboxRealm },
      awaitPromise: true,
      resultOwnership: "none",
    },
    "no such frame"
  );

  const preloadState = await evaluate(sandbox, "globalThis.preloaded");
  assert(preloadState.result?.value === true, JSON.stringify(preloadState));
  const stack = await evaluate(sandbox, 'new Error("evaluate").stack');
  const invoked = await callFunction(sandbox,
    'emit => { emit(new Error("call").stack); return true; }', [channel]);
  assert(invoked.result?.value === true, JSON.stringify(invoked));
  // The preload can also run in a provisional about:blank realm on navigation.
  // Test the messages from the live sandbox that was evaluated and called above.
  const fromCurrentRealm = () => messages.filter(message =>
    message.source.realm === preloadState.realm
  );
  const end = Date.now() + 5000;
  while (fromCurrentRealm().length < 2 && Date.now() < end) {
    await sleep(20);
  }
  const currentMessages = fromCurrentRealm();
  assert(currentMessages.length === 2,
    `expected two messages from the live sandbox: ${JSON.stringify(messages)}`);
  for (const message of currentMessages) {
    assert(message.channel === channel.value.channel && message.source.context === context,
      `wrong sandbox channel source: ${JSON.stringify(message)}`);
  }
  for (const value of [stack.result?.value, ...currentMessages.map(message => message.data.value)]) {
    assert(typeof value === "string" && /@.*:\d+:\d+/.test(value) &&
      !/debugger eval code|chrome:\/\/remote/i.test(value), `unexpected sandbox stack: ${value}`);
  }
  const debuggee = await call("agentfox:debug.run", { context, action: "debuggee-status" });
  assert(debuggee.diagnosticCreatesDebugger === false &&
    debuggee.coverage.unavailableProcesses === 0 && debuggee.debuggerAttachedRealms === 0,
    `native probe found a debuggee or did not inspect all runtimes: ${JSON.stringify(debuggee)}`);
  await call("script.removePreloadScript", { script: preload.script });

  const { stdout: listeners } = await execFile("lsof", [
    "-nP",
    "-a",
    "-p",
    String(child.pid),
    "-iTCP",
    "-sTCP:LISTEN",
  ]).catch(error => ({ stdout: error.stdout ?? "" }));
  assert(!listeners.trim(), `browser opened a TCP listener:\n${listeners}`);
  assert(
    !/(AddressSanitizer|Assertion failure|MOZ_CRASH)/.test(stderr),
    `native lifecycle diagnostics failed:\n${stderr}`
  );

  const report = {
    frames: { crossOrigin: true, count: children.length },
    handles: {
      crossRealmRejected: true,
      disown: true,
      domNode: true,
      navigationInvalidation: true,
      object: true,
    },
    promises: { reject: true, resolve: true },
    sandboxes: { channels: true, debuggerAttached: false, isolated: true, navigationInvalidation: true, reused: true },
    tcpListeners: 0,
    workers: {
      enumeration: true,
      execution: true,
      handles: true,
      lifecycle: true,
      promiseTermination: true,
      stressCycles: 25,
    },
  };
  console.log(JSON.stringify(report));

  await call("browser.close");
} finally {
  child.stdio[3].end();
  await Promise.race([
    new Promise(resolve => child.once("exit", resolve)),
    sleep(5_000),
  ]);
  if (child.exitCode === null) {
    child.kill("SIGKILL");
  }
  await rm(profile, { recursive: true, force: true });
}
