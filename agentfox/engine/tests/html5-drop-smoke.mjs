import { execFile as execFileCallback, spawn } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const browser = process.argv[2];
const headed = process.argv.includes("--headed");
if (!browser) {
  throw new Error("usage: node html5-drop-smoke.mjs /path/to/agentfox-engine/agentfox");
}

const page = `<!doctype html>
<meta charset="utf-8">
<title>AgentFox trusted HTML5 drop</title>
<style>
  body { min-height: 2600px; font: 16px sans-serif; }
  .row { display: block; margin: 26px; }
  #hover { width: 120px; height: 50px; margin: 40px; }
  #drag { width: 70px; height: 45px; margin: 30px; background: #d55; }
  #drop { width: 110px; height: 70px; margin: 30px 0 0 310px; background: #55d; }
  #reject { width: 110px; height: 70px; margin: 20px 0 0 600px; background: #777; }
</style>
<button class="row">button</button>
<input class="row"><input class="row" type="checkbox">
<select class="row"><option>option</option></select>
<input class="row" type="file"><div id="hover"></div>
<div id="drag" draggable="true">drag</div>
<div id="drop">accept</div>
<div id="reject">reject</div>
<script>
  window.events = [];
  window.dropCount = 0;
  window.dropPayload = null;
  window.resetFixture = () => {
    events = [];
    dropCount = 0;
    dropPayload = null;
  };
  const types = [
    'pointermove', 'pointerdown', 'pointerup',
    'mousemove', 'mousedown', 'mouseup',
    'dragstart', 'dragenter', 'dragover', 'dragleave', 'drop', 'dragend'
  ];
  for (const type of types) {
    addEventListener(type, event => {
      const transfer = event.dataTransfer;
      events.push({
        type,
        trusted: event.isTrusted,
        target: event.target?.id || '',
        x: Number.isFinite(event.clientX) ? event.clientX : null,
        y: Number.isFinite(event.clientY) ? event.clientY : null,
        types: transfer ? [...transfer.types] : [],
        data: transfer?.getData('text/plain') || '',
        dropEffect: transfer?.dropEffect || '',
        effectAllowed: transfer?.effectAllowed || '',
      });
    }, true);
  }
  drag.addEventListener('dragstart', event => {
    event.dataTransfer.setData('text/plain', 'agentfox');
  });
  drop.addEventListener('dragenter', event => event.preventDefault());
  drop.addEventListener('dragover', event => event.preventDefault());
  drop.addEventListener('drop', event => {
    event.preventDefault();
    dropCount++;
    dropPayload = event.dataTransfer.getData('text/plain');
  });
</script>`;

const server = createServer((_request, response) => {
  response.writeHead(200, {
    "cache-control": "no-store",
    "content-type": "text/html; charset=utf-8",
  });
  response.end(page);
});
await new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(0, "127.0.0.1", resolve);
});
const address = server.address();
const url = `http://127.0.0.1:${address.port}/`;

const profile = await mkdtemp(join(tmpdir(), "agentfox-html5-drop-"));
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
const waiters = new Map();
child.stdio[3].on("error", () => {});
child.stdio[4].on("error", () => {});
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

async function expectError(method, params) {
  try {
    await call(method, params);
  } catch (error) {
    if (error.bidi?.type === "error") {
      return error.bidi;
    }
    throw error;
  }
  throw new Error(`${method} unexpectedly succeeded`);
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const evaluate = expression =>
  call("script.evaluate", {
    expression,
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
const jsonValue = async expression => {
  const result = await evaluate(`JSON.stringify(${expression})`);
  return JSON.parse(result.result.value);
};
const locate = async selector => {
  const result = await call("browsingContext.locateNodes", {
    context,
    locator: { type: "css", value: selector },
  });
  const sharedId = result.nodes[0]?.sharedId;
  assert(sharedId, `${selector} has no sharedId`);
  return sharedId;
};
const elementOrigin = sharedId => ({
  type: "element",
  element: { sharedId },
});
const pointer = actions => [
  {
    type: "pointer",
    id: "agentfox-drop-mouse",
    parameters: { pointerType: "mouse" },
    actions,
  },
];
const perform = actions =>
  call("input.performActions", { context, actions: pointer(actions) });
const release = () => call("input.releaseActions", { context });

async function reset() {
  await release();
  await evaluate("resetFixture(); true");
}

async function stateUntil(predicate, description, timeout = 5_000) {
  const deadline = Date.now() + timeout;
  let state;
  while (Date.now() < deadline) {
    state = await jsonValue("({dropCount, dropPayload, events})");
    if (predicate(state)) {
      return state;
    }
    await sleep(25);
  }
  throw new Error(`${description}: ${JSON.stringify(state)}`);
}

function eventIndex(events, type, target) {
  return events.findIndex(
    event => event.type === type && (target === undefined || event.target === target)
  );
}

function assertAccepted(name, state) {
  const { events } = state;
  const dragStart = eventIndex(events, "dragstart", "drag");
  const dragEnter = eventIndex(events, "dragenter", "drop");
  const dragOver = eventIndex(events, "dragover", "drop");
  const drop = eventIndex(events, "drop", "drop");
  const dragEnd = eventIndex(events, "dragend", "drag");
  assert(state.dropCount === 1, `${name}: expected one drop`);
  assert(state.dropPayload === "agentfox", `${name}: wrong drop payload`);
  assert(
    [dragStart, dragEnter, dragOver, drop, dragEnd].every(index => index >= 0),
    `${name}: incomplete drag sequence ${JSON.stringify(events)}`
  );
  assert(
    dragStart < dragEnter && dragEnter < dragOver && dragOver < drop && drop < dragEnd,
    `${name}: wrong drag order ${JSON.stringify(events.map(event => event.type))}`
  );
  const dropEvent = events[drop];
  assert(dropEvent.types.includes("text/plain"), `${name}: missing transfer type`);
  assert(dropEvent.data === "agentfox", `${name}: drop event lost transfer data`);
  for (const event of events) {
    assert(event.trusted === true, `${name}: untrusted ${event.type}`);
  }
  for (const type of ["pointermove", "pointerdown", "mousemove", "mousedown"]) {
    assert(eventIndex(events, type, "drag") >= 0, `${name}: missing trusted ${type}`);
  }
}

async function acceptedVariant(name, run) {
  await reset();
  await run();
  const state = await stateUntil(
    value => eventIndex(value.events, "dragend", "drag") >= 0,
    `${name} did not finish`
  );
  await release();
  assertAccepted(name, state);
  return {
    data: state.dropPayload,
    dropCount: state.dropCount,
    inputStart: ["pointermove", "mousemove", "pointerdown", "mousedown"],
    released: true,
    sequence: [
      "dragstart:drag",
      "dragenter:drop",
      "dragover:drop",
      "drop:drop",
      "dragend:drag",
    ],
    trusted: true,
  };
}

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

let context;
try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  context = (await call("browsingContext.getTree")).contexts[0]?.context;
  assert(context, "initial browsing context is missing");
  await call("browsingContext.navigate", { context, url, wait: "complete" });

  const drag = await locate("#drag");
  const drop = await locate("#drop");
  const reject = await locate("#reject");
  const origin = {
    drag: elementOrigin(drag),
    drop: elementOrigin(drop),
    reject: elementOrigin(reject),
  };
  const centers = await jsonValue(`(() => Object.fromEntries(
    ['drag', 'drop', 'reject'].map(id => {
      const rect = document.querySelector('#' + id).getBoundingClientRect();
      return [id, {x: rect.left + rect.width / 2, y: rect.top + rect.height / 2}];
    })
  ))()`);
  const viewport = await jsonValue("({width:innerWidth,height:innerHeight,scrollY})");

  const matrix = {};
  for (const duration of [0, 300, 800]) {
    const name = `element-${duration}`;
    matrix[name] = await acceptedVariant(name, () =>
      perform([
        { type: "pointerMove", x: 0, y: 0, origin: origin.drag },
        { type: "pointerDown", button: 0 },
        { type: "pointerMove", x: 0, y: 0, duration, origin: origin.drop },
        { type: "pointerUp", button: 0 },
      ])
    );
  }

  matrix["rust-shaped"] = await acceptedVariant("rust-shaped", () =>
    perform([
      ...Array.from({ length: 17 }, (_value, index) => ({
        type: "pointerMove",
        x: Math.round(centers.drag.x + 40 - ((index + 1) * 40) / 17),
        y: Math.round(centers.drag.y - 35 + ((index + 1) * 35) / 17),
        duration: 11,
        origin: "viewport",
      })),
      { type: "pointerMove", x: 0, y: 0, duration: 53, origin: origin.drag },
      { type: "pointerDown", button: 0 },
      { type: "pause", duration: 119 },
      { type: "pointerMove", x: 0, y: 0, duration: 474, origin: origin.drop },
      { type: "pause", duration: 172 },
      { type: "pointerUp", button: 0 },
    ])
  );

  matrix["viewport-intermediate"] = await acceptedVariant(
    "viewport-intermediate",
    () =>
      perform([
        { type: "pointerMove", ...centers.drag, origin: "viewport" },
        { type: "pointerDown", button: 0 },
        { type: "pause", duration: 80 },
        {
          type: "pointerMove",
          x: Math.round((centers.drag.x + centers.drop.x) / 2),
          y: centers.drag.y,
          duration: 120,
          origin: "viewport",
        },
        {
          type: "pointerMove",
          ...centers.drop,
          duration: 300,
          origin: "viewport",
        },
        { type: "pause", duration: 100 },
        { type: "pointerUp", button: 0 },
      ])
  );

  matrix["immediate-release"] = await acceptedVariant(
    "immediate-release",
    async () => {
      await perform([
        { type: "pointerMove", x: 0, y: 0, origin: origin.drag },
        { type: "pointerDown", button: 0 },
        { type: "pointerMove", x: 0, y: 0, duration: 300, origin: origin.drop },
        { type: "pause", duration: 100 },
        { type: "pointerUp", button: 0 },
      ]);
      await release();
    }
  );

  matrix["split-command"] = await acceptedVariant("split-command", async () => {
    await perform([
      { type: "pointerMove", x: 0, y: 0, origin: origin.drag },
      { type: "pointerDown", button: 0 },
      { type: "pause", duration: 80 },
    ]);
    await perform([
      { type: "pointerMove", x: 0, y: 0, duration: 300, origin: origin.drop },
      { type: "pause", duration: 100 },
      { type: "pointerUp", button: 0 },
    ]);
  });

  matrix["release-only"] = await acceptedVariant("release-only", async () => {
    await perform([
      { type: "pointerMove", x: 0, y: 0, origin: origin.drag },
      { type: "pointerDown", button: 0 },
      { type: "pointerMove", x: 0, y: 0, duration: 300, origin: origin.drop },
      { type: "pause", duration: 100 },
    ]);
    await release();
  });

  await reset();
  await perform([
    { type: "pointerMove", x: 0, y: 0, origin: origin.drag },
    { type: "pointerDown", button: 0 },
    { type: "pointerMove", x: 0, y: 0, duration: 300, origin: origin.reject },
    { type: "pointerUp", button: 0 },
  ]);
  const rejected = await stateUntil(
    value => eventIndex(value.events, "dragend", "drag") >= 0,
    "rejected target did not finish"
  );
  await release();
  assert(rejected.dropCount === 0, "rejected target unexpectedly received drop");
  assert(
    eventIndex(rejected.events, "drop", "reject") < 0,
    "rejected target received a drop event"
  );
  assert(
    eventIndex(rejected.events, "dragover", "reject") >= 0,
    "rejected target did not receive trusted dragover"
  );
  assert(
    rejected.events
      .filter(event => /^(drag|drop)/.test(event.type))
      .every(event => event.trusted),
    "rejected target received an untrusted drag event"
  );
  matrix["rejected-target"] = {
    dropCount: 0,
    dragend: true,
    trusted: true,
  };

  await reset();
  await perform([
    { type: "pointerMove", x: 0, y: 0, origin: origin.drag },
    { type: "pointerDown", button: 0 },
  ]);
  await expectError(
    "input.performActions",
    {
      context,
      actions: pointer([
        { type: "pointerMove", x: -1000, y: -1000, origin: "viewport" },
      ]),
    }
  );
  await release();
  const healthy = await evaluate("6 * 7");
  assert(healthy.result.value === 42, "input error corrupted the BiDi session");
  matrix["error-cleanup"] = { postErrorValue: 42, released: true };

  const browserPids = await processTree(child.pid);
  for (const pid of browserPids) {
    const command = await readFile(`/proc/${pid}/cmdline`, "utf8").catch(() => "");
    assert(
      !/(node|python|geckodriver|marionette|playwright|juggler)/i.test(command),
      `browser spawned forbidden runtime ${command.replaceAll("\0", " ")}`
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
    `HTML5 drop diagnostics failed:\n${stderr}`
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
      bug: 1515879,
      forbiddenRuntimeDescendants: 0,
      geometry: { centers, viewport },
      matrix,
      processLeaks: 0,
      tcpListeners: 0,
      transport: "inherited-fd-3-4",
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
