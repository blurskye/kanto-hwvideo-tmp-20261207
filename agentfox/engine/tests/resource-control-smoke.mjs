import { execFile as execFileCallback, spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const browser = process.argv[2];
if (!browser) {
  throw new Error("usage: node resource-control-smoke.mjs /path/to/agentfox-engine/agentfox");
}

const profile = await mkdtemp(join(tmpdir(), "agentfox-resource-"));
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

function sleep(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

function deserialize(remote) {
  if (remote.type === "object") {
    return Object.fromEntries(
      remote.value.map(([key, value]) => [key, deserialize(value)])
    );
  }
  if (remote.type === "array") {
    return remote.value.map(deserialize);
  }
  return remote.value;
}

async function evaluate(context, expression) {
  const result = await call("script.evaluate", {
    expression,
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
  if (result.type !== "success") {
    throw new Error(`evaluation failed: ${JSON.stringify(result)}`);
  }
  return deserialize(result.result);
}

async function waitFor(context, expression, timeout = 10_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    try {
      if (await evaluate(context, expression)) {
        return;
      }
    } catch {}
    await sleep(100);
  }
  throw new Error(`condition did not become true: ${expression}`);
}

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const initialTree = await call("browsingContext.getTree");
  const target = initialTree.contexts[0]?.context;
  if (!target) {
    throw new Error("initial browsing context is missing");
  }
  const control = (
    await call("browsingContext.create", {
      background: true,
      referenceContext: target,
      type: "tab",
    })
  ).context;

  await evaluate(
    target,
    `(() => {
      document.body.innerHTML = '<main id="retained">live DOM</main>';
      window.__agentFoxCounts = { timer: 0, raf: 0, messages: 0 };
      setInterval(() => window.__agentFoxCounts.timer++, 10);
      const frame = () => {
        window.__agentFoxCounts.raf++;
        requestAnimationFrame(frame);
      };
      requestAnimationFrame(frame);
      const source = \`let ticks = 0;
        setInterval(() => ticks++, 10);
        onmessage = event => {
          if (event.data === "get") postMessage({ type: "value", ticks });
        };\`;
      window.__agentFoxWorker = new Worker(
        URL.createObjectURL(new Blob([source], { type: 'text/javascript' }))
      );
      window.__agentFoxWorker.onmessage = event => {
        if (event.data.type === 'value') {
          window.__agentFoxWorkerValue = event.data.ticks;
          window.__agentFoxWorkerReady?.();
        }
        window.__agentFoxCounts.messages++;
      };
      window.__agentFoxFrame = document.createElement('iframe');
      window.__agentFoxFrame.srcdoc =
        '<script>window.ticks=0;setInterval(()=>window.ticks++,10)<\\/script>';
      document.body.append(window.__agentFoxFrame);
      return new Promise(resolve => {
        window.__agentFoxFrame.onload = () => resolve(true);
      });
    })()`
  );

  const sample = () =>
    evaluate(
      target,
      `new Promise(resolve => {
        window.__agentFoxWorkerReady = () => resolve({
          ...window.__agentFoxCounts,
          worker: window.__agentFoxWorkerValue,
          frame: window.__agentFoxFrame.contentWindow.ticks,
          marker: document.querySelector('#retained')?.textContent
        });
        window.__agentFoxWorker.postMessage('get');
      })`
    );
  await sleep(400);
  const before = await sample();
  if (
    before.timer < 10 ||
    before.raf < 5 ||
    before.worker < 10 ||
    before.frame < 10
  ) {
    throw new Error(`measurement loops did not start: ${JSON.stringify(before)}`);
  }

  const frozen = await call("agentfox:resource.freeze", { context: target });
  if (!frozen.policy.frozen) {
    throw new Error(`freeze was not recorded: ${JSON.stringify(frozen)}`);
  }
  await sleep(1_000);
  const frozenTree = await call("browsingContext.getTree");
  if (!frozenTree.contexts.some(context => context.context === target)) {
    throw new Error("frozen context disappeared from the context tree");
  }
  const status = await call("agentfox:resource.status", { context: target });
  if (!status.policy.frozen) {
    throw new Error(`frozen status was lost: ${JSON.stringify(status)}`);
  }
  await call("agentfox:resource.thaw", { context: target });
  const afterFreeze = await sample();
  const frozenDelta = {
    timer: afterFreeze.timer - before.timer,
    raf: afterFreeze.raf - before.raf,
    worker: afterFreeze.worker - before.worker,
    frame: afterFreeze.frame - before.frame,
  };
  if (
    frozenDelta.timer > 20 ||
    frozenDelta.raf > 10 ||
    frozenDelta.worker > 20 ||
    frozenDelta.frame > 20
  ) {
    throw new Error(`work continued while frozen: ${JSON.stringify(frozenDelta)}`);
  }
  if (afterFreeze.marker !== "live DOM") {
    throw new Error("freeze did not retain the live DOM");
  }

  await sleep(300);
  const afterThaw = await sample();
  if (
    afterThaw.timer <= afterFreeze.timer + 5 ||
    afterThaw.raf <= afterFreeze.raf + 3 ||
    afterThaw.worker <= afterFreeze.worker + 5 ||
    afterThaw.frame <= afterFreeze.frame + 5
  ) {
    throw new Error(
      `timer, rAF, or worker did not resume: ${JSON.stringify({ afterFreeze, afterThaw })}`
    );
  }

  const policy = await call("agentfox:resource.setPolicy", {
    context: target,
    policy: { frozen: true },
  });
  if (!policy.policy.frozen) {
    throw new Error("setPolicy did not freeze the context");
  }
  const cleared = await call("agentfox:resource.clearPolicy", {
    context: target,
  });
  if (cleared.policy.frozen) {
    throw new Error("clearPolicy did not thaw the context");
  }
  await expectError(
    "agentfox:resource.freeze",
    { context: "missing-context" },
    "no such frame"
  );
  await expectError(
    "agentfox:resource.setPolicy",
    { context: target, policy: { cpu: 1 } },
    "invalid argument"
  );

  const navigationUrl =
    "data:text/html,<main id='navigated'>navigation policy</main>";
  await call("agentfox:resource.freeze", { context: target });
  await call("browsingContext.navigate", {
    context: target,
    url: navigationUrl,
    wait: "none",
  });
  await sleep(300);
  const navigationPolicy = await call("agentfox:resource.getPolicy", {
    context: target,
  });
  if (!navigationPolicy.policy.frozen) {
    throw new Error("freeze policy did not survive navigation");
  }
  await call("agentfox:resource.thaw", { context: target });
  await waitFor(
    target,
    `document.querySelector('#navigated')?.textContent === 'navigation policy'`
  );

  await evaluate(
    target,
    `(() => {
      history.pushState({ agentfox: 1 }, '', '#restored');
      window.__agentFoxUnsaved = 'must be discarded';
      return location.href;
    })()`
  );
  await expectError(
    "agentfox:resource.discard",
    { context: target },
    "unsupported operation"
  );
  await call("browsingContext.activate", { context: control });
  const discarded = await call("agentfox:resource.discard", {
    context: target,
  });
  if (
    !discarded.discarded ||
    !discarded.resource ||
    discarded.processesBefore.length < 1
  ) {
    throw new Error(`discard failed: ${JSON.stringify(discarded)}`);
  }
  const discardedStatus = await call("agentfox:resource.status", {
    resource: discarded.resource,
  });
  if (
    !discardedStatus.discarded ||
    discardedStatus.context !== null ||
    discardedStatus.activeProcesses.length !== 0
  ) {
    throw new Error(
      `discarded status is incoherent: ${JSON.stringify(discardedStatus)}`
    );
  }
  const treeAfterDiscard = await call("browsingContext.getTree");
  if (treeAfterDiscard.contexts.some(context => context.context === target)) {
    throw new Error("discard retained the destroyed browsing context id");
  }

  const restored = await call("agentfox:resource.restore", {
    resource: discarded.resource,
  });
  if (!restored.context || restored.context !== target || restored.discarded) {
    throw new Error(
      `restore did not preserve the tab's BiDi identity: ${JSON.stringify(restored)}`
    );
  }
  await waitFor(
    restored.context,
    `location.hash === '#restored' && history.state?.agentfox === 1`
  );
  const restoredState = await evaluate(
    restored.context,
    `({
      url: location.href,
      historyState: history.state?.agentfox,
      unsavedStateLost: typeof window.__agentFoxUnsaved === 'undefined'
    })`
  );
  if (
    restoredState.historyState !== 1 ||
    !restoredState.url.endsWith("#restored") ||
    !restoredState.unsavedStateLost
  ) {
    throw new Error(`restored state is incoherent: ${JSON.stringify(restoredState)}`);
  }

  const { stdout: listeners } = await execFile("lsof", [
    "-nP",
    "-a",
    "-p",
    String(child.pid),
    "-iTCP",
    "-sTCP:LISTEN",
  ]).catch(error => ({ stdout: error.stdout ?? "" }));
  if (listeners.trim()) {
    throw new Error(`browser opened a TCP listener:\n${listeners}`);
  }

  console.log(
    JSON.stringify({
      contextIdentity: {
        beforeDiscard: target,
        afterRestore: restored.context,
        stable: target === restored.context,
      },
      discard: {
        activeProcessesAfterDiscard: discardedStatus.activeProcesses,
        liveStateLost: restoredState.unsavedStateLost,
        processesBefore: discarded.processesBefore,
        sessionHistoryRestored: restoredState.historyState === 1,
        urlRestored: restoredState.url,
      },
      freeze: {
        before,
        delta: frozenDelta,
        navigationPolicyPersisted: navigationPolicy.policy.frozen,
        retainedDOM: afterFreeze.marker,
        resumed: {
          raf: afterThaw.raf - afterFreeze.raf,
          timer: afterThaw.timer - afterFreeze.timer,
          worker: afterThaw.worker - afterFreeze.worker,
          frame: afterThaw.frame - afterFreeze.frame,
        },
      },
      tcpListeners: 0,
    })
  );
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
