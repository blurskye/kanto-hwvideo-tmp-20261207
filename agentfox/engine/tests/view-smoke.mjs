import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

// The embedding-host view module: tab state, change events, mute, and one
// native wheel notch or touchpad-pan sample per call.
const browser = process.argv[2];
const headed = process.argv.includes("--headed");
if (!browser) {
  throw new Error("usage: node view-smoke.mjs /path/to/agentfox-engine/agentfox [--headed]");
}

const profile = await mkdtemp(join(tmpdir(), "agentfox-view-"));
await writeFile(
  join(profile, "user.js"),
  'user_pref("browser.shell.checkDefaultBrowser", false);\n' +
    'user_pref("browser.startup.page", 0);\n'
);
const child = spawn(
  browser,
  [
    "--no-remote",
    ...(headed ? [] : ["--headless"]),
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
let changes = 0;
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
    if (packet.method === "agentfox:view.changed") {
      changes++;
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

function check(condition, message) {
  if (!condition) {
    throw new Error(message);
  }
}

async function scrollY(context) {
  const result = await call("script.evaluate", {
    expression: "Math.round(scrollY)",
    target: { context },
    awaitPromise: false,
    resultOwnership: "none",
  });
  return result.result.value;
}

async function until(read, accept, label, timeout = 8_000) {
  const deadline = Date.now() + timeout;
  let value;
  while (Date.now() < deadline) {
    value = await read();
    if (accept(value)) {
      return value;
    }
    await sleep(50);
  }
  throw new Error(`${label}: last value ${JSON.stringify(value)}`);
}

const tabOf = (state, context) => state.tabs.find(tab => tab.context === context);

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const target = (await call("browsingContext.getTree")).contexts[0]?.context;
  check(target, "initial browsing context is missing");
  await call("session.subscribe", { events: ["agentfox:view.changed"] });
  const watching = await call("agentfox:view.watch");
  check(watching.windows === 1, `expected one watched window, got ${watching.windows}`);
  check((await call("agentfox:view.watch")).windows === 1, "watch must be idempotent");

  await call("browsingContext.navigate", {
    context: target,
    url: "data:text/html,<title>View</title><body style='margin:0;height:20000px'>tall",
    wait: "complete",
  });
  const first = await until(
    () => call("agentfox:view.state"),
    state => tabOf(state, target)?.title === "View" && !tabOf(state, target).busy,
    "tab state after navigation"
  );
  const tab = tabOf(first, target);
  check(first.tabs.length === 1 && first.truncated === false, "expected exactly one tab");
  check(tab.selected === true, "the only tab must be selected");
  check(tab.url.startsWith("data:text/html"), `unexpected url ${tab.url}`);
  check(tab.audible === false && tab.muted === false, "a silent tab is neither audible nor muted");
  check(typeof tab.canGoBack === "boolean" && tab.canGoForward === false, "history state is missing");
  check(tab.icon === null || tab.icon.startsWith("data:image/"), "icons are data URLs only");
  check(changes > 0, "navigation must report a change");

  const beforeMute = changes;
  check((await call("agentfox:view.mute", { context: target, muted: true })).muted === true, "mute");
  await until(() => call("agentfox:view.state"), state => tabOf(state, target).muted, "muted state");
  await until(async () => changes, value => value > beforeMute, "mute change event");
  check((await call("agentfox:view.mute", { context: target, muted: false })).muted === false, "unmute");

  const second = (await call("browsingContext.create", { type: "tab" })).context;
  const two = await until(
    () => call("agentfox:view.state"),
    state => state.tabs.length === 2 && tabOf(state, second)?.selected,
    "second tab selected"
  );
  check(tabOf(two, target).selected === false, "only one tab is selected");
  await call("browsingContext.activate", { context: target });
  await until(() => call("agentfox:view.state"), state => tabOf(state, target).selected, "first tab reselected");

  // A wheel notch is animated by Gecko; a pan follows its samples.
  await call("agentfox:view.wheel", { context: target, x: 200, y: 200, deltaY: 114 });
  const afterNotch = await until(() => scrollY(target), value => value > 0, "wheel notch scrolled");
  await sleep(600);
  const settled = await scrollY(target);
  await call("agentfox:view.wheel", { context: target, x: 200, y: 200, phase: "begin" });
  for (let sample = 0; sample < 6; sample++) {
    await call("agentfox:view.wheel", { context: target, x: 200, y: 200, deltaY: 40, phase: "update" });
  }
  await call("agentfox:view.wheel", { context: target, x: 200, y: 200, phase: "end" });
  const afterPan = await until(() => scrollY(target), value => value >= settled + 120, "touchpad pan scrolled");

  await expectError("agentfox:view.wheel", { context: target, x: 1, y: 1, phase: "bogus" }, "invalid argument");
  await expectError("agentfox:view.wheel", { context: target, x: 1, y: 1, deltaY: 1e9 }, "invalid argument");
  await expectError("agentfox:view.mute", { context: "missing", muted: true }, "no such frame");
  await expectError("agentfox:view.mute", { context: target, muted: "yes" }, "invalid argument");

  console.log(
    JSON.stringify({
      headed,
      tabs: two.tabs.length,
      changes,
      notch: { requested: 114, first: afterNotch, settled },
      pan: { requested: 240, scrolled: afterPan - settled },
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
