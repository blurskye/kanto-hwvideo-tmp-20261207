import assert from "node:assert/strict";
import { spawn, execFile } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const [binary, ...flags] = process.argv.slice(2);
const osReference = flags.includes("--x11-reference");
const headed = flags.includes("--headed") || osReference;
assert(binary && flags.every(flag => ["--headed", "--x11-reference"].includes(flag)),
  "usage: stealth-tells-smoke.mjs /path/to/agentfox [--headed | --x11-reference]");
if (osReference) {
  assert(process.env.DISPLAY && !process.env.WAYLAND_DISPLAY,
    "--x11-reference needs an isolated X11 display with XTEST");
}

// Stringified into the page, not run in an automation realm.
async function fixture(frameURL, label, input) {
  const captureNavigator = () => ({
    webdriver: navigator.webdriver ?? null,
    hasWebdriver: "webdriver" in navigator,
  });
  const native = [
    Object.getOwnPropertyDescriptor(Navigator.prototype, "webdriver").get,
    Document.prototype.hasFocus,
    Window.prototype.open ?? window.open,
    EventTarget.prototype.addEventListener,
    Function.prototype.toString,
  ].map(fn => Function.prototype.toString.call(fn));
  const popup = window.open("about:blank", "_blank");
  const popupBlocked = popup === null;
  popup?.close();
  const windowGeometry = () => Object.fromEntries(
    ["innerWidth", "innerHeight", "outerWidth", "outerHeight", "screenX",
      "screenY", "mozInnerScreenX", "mozInnerScreenY", "devicePixelRatio"]
      .map(key => [key, window[key]])
  );
  const geometry = windowGeometry();
  geometry.screen = Object.fromEntries(
    ["width", "height", "availWidth", "availHeight", "availLeft", "availTop"]
      .map(key => [key, screen[key]])
  );
  function siteStackMarker() {
    return new Error("site stack").stack.split("\n").slice(0, 2);
  }
  const report = {
    ...captureNavigator(),
    globals: Object.getOwnPropertyNames(window).sort(),
    navigatorPrototype: Object.getOwnPropertyNames(Navigator.prototype).sort(),
    native,
    stack: siteStackMarker(),
    popupBlocked,
    dump: typeof window.dump,
    focus: document.hasFocus(),
    visibility: document.visibilityState,
    notification: Notification.permission,
    push: typeof PushManager,
    geometry,
  };

  const postReport = data => fetch("/report/" + label, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });

  const events = [];
  const eventTypes = [
    "pointerover", "pointerenter", "pointermove", "pointerdown", "pointerup",
    "mouseover", "mouseenter", "mousemove", "mousedown", "mouseup", "click",
    "focus", "blur", "focusin", "focusout", "keydown", "keypress", "keyup",
    "beforeinput", "input", "wheel",
  ];
  for (const type of eventTypes) {
    document.addEventListener(type, event => {
      const entry = { type, target: event.target.id ?? "", trusted: event.isTrusted, time: event.timeStamp };
      if (event instanceof MouseEvent) {
        entry.innerScreenX = window.mozInnerScreenX;
        entry.innerScreenY = window.mozInnerScreenY;
        for (const key of ["mozInputSource", "screenX", "screenY", "clientX", "clientY",
          "movementX", "movementY", "button", "buttons", "which", "detail"]) {
          entry[key] = event[key];
        }
      }
      if (event instanceof PointerEvent) {
        for (const key of ["pointerType", "pointerId", "pressure", "width", "height",
          "tiltX", "tiltY", "isPrimary"]) {
          entry[key] = event[key];
        }
        entry.coalesced = event.getCoalescedEvents().map(sample => [
          sample.clientX, sample.clientY, sample.movementX, sample.movementY, sample.timeStamp,
        ]);
      }
      if (event instanceof KeyboardEvent) {
        entry.documentFocused = document.hasFocus();
        for (const key of ["key", "code", "keyCode", "location", "repeat"]) {
          entry[key] = event[key];
        }
      }
      if (event instanceof WheelEvent) {
        entry.deltaMode = event.deltaMode; // Read first; Gecko has legacy delta unit compatibility.
        entry.deltaY = event.deltaY;
        entry.deltaX = event.deltaX;
      }
      events.push(entry);
      if (input && type === "click" && entry.target === "finish") {
        void postReport({ events, value: document.getElementById("entry").value });
      }
    }, { capture: true, passive: true });
  }

  function frame(url) {
    return new Promise(resolve => {
      const iframe = document.createElement("iframe");
      iframe.hidden = true;
      iframe.src = url;
      const receive = event => {
        if (event.source === iframe.contentWindow && event.origin === new URL(url, location.href).origin) {
          window.removeEventListener("message", receive);
          resolve(event.data);
        }
      };
      window.addEventListener("message", receive);
      document.body.append(iframe);
    });
  }
  const message = port => new Promise(resolve => {
    port.onmessage = event => resolve(event.data);
  });
  const dedicated = new Worker("/dedicated.js");
  const dedicatedReport = message(dedicated);
  const shared = new SharedWorker("/shared.js", label);
  const sharedReport = message(shared.port);
  const registration = await navigator.serviceWorker.register("/service.js");
  const service = (await navigator.serviceWorker.ready).active;
  const channel = new MessageChannel();
  service.postMessage("report", [channel.port2]);
  const [same, cross, worker, sharedWorker, serviceWorker, permissions] = await Promise.all([
    frame("/frame"),
    frame(frameURL),
    dedicatedReport,
    sharedReport,
    message(channel.port1),
    Promise.all(["notifications", "geolocation", "push"].map(async name =>
      (await navigator.permissions.query({ name, ...(name === "push" && { userVisibleOnly: true }) })).state
    )),
  ]);
  dedicated.terminate();
  shared.port.close();
  channel.port1.close();
  await registration.unregister();
  Object.assign(report, { realms: { same, cross, worker, sharedWorker, serviceWorker }, permissions });
  if (label === "baseline" && input) {
    // The independent release build still lays out chrome after document load.
    // Wait before handing absolute XTEST coordinates to the server.
    await new Promise(resolve => setTimeout(resolve, 1000));
    Object.assign(geometry, windowGeometry());
  }
  await postReport(report);
}

const reports = new Map();
const requests = new Map();
const workerReport = '{webdriver: navigator.webdriver ?? null, hasWebdriver: "webdriver" in navigator}';
const scripts = {
  "/dedicated.js": "postMessage(" + workerReport + ");",
  "/shared.js": "onconnect = e => e.ports[0].postMessage(" + workerReport + ");",
  "/service.js": 'self.addEventListener("activate", e => e.waitUntil(clients.claim()));' +
    'self.addEventListener("message", e => e.ports[0].postMessage(' + workerReport + '));',
};
let crossURL;
function nativeInputFixture() {
  const pane = document.querySelector("#pane");
  const events = [];
  for (const type of ["pointermove", "wheel", "DOMMouseScroll", "MozMousePixelScroll", "scroll", "dblclick"]) {
    pane.addEventListener(type, e => {
      const entry = { type, trusted: e.isTrusted, time: e.timeStamp, now: performance.now() };
      if (type === "pointermove") {
        entry.samples = e.getCoalescedEvents().map(s => s.timeStamp);
        // A heavy handler, once: later moves queue and must arrive coalesced.
        const busy = window.nativeInputBusyMs;
        window.nativeInputBusyMs = 0;
        for (const until = performance.now() + (busy || 0); performance.now() < until;);
      } else if (type === "wheel") {
        entry.mode = e.deltaMode; // Read mode first to retain line units.
        entry.dy = e.deltaY;
        entry.legacy = e.wheelDeltaY;
      } else if (type === "dblclick") {
        entry.detail = e.detail;
      }
      events.push(entry);
    }, { passive: true });
  }
  window.nativeInputEvents = events;
}

async function handleRequest(req, res) {
  const { pathname } = new URL(req.url, "http://localhost");
  res.setHeader("Cache-Control", "no-store");
  if (req.method === "POST" && pathname.startsWith("/report/")) {
    try {
      let data = "";
      for await (const chunk of req) {
        data += chunk;
        if (data.length > 512 * 1024) throw new Error("fixture report too large");
      }
      const label = pathname.slice("/report/".length);
      const queue = reports.get(label) ?? [];
      queue.push(JSON.parse(data));
      reports.set(label, queue);
      res.writeHead(204).end();
    } catch {
      res.writeHead(400).end();
    }
  } else if (Object.hasOwn(scripts, pathname)) {
    res.setHeader("Content-Type", "text/javascript");
    res.end(scripts[pathname]);
  } else if (pathname === "/frame") {
    res.setHeader("Content-Type", "text/html");
    res.end("<!doctype html><script>parent.postMessage(" + workerReport + ', "*")</script>');
  } else if (pathname === "/native-input") {
    res.setHeader("Content-Type", "text/html");
    res.end('<!doctype html><style>#pane{width:90vw;height:55vh;overflow:auto}' +
      '#contents{height:4000px;background:linear-gradient(white,grey)}</style>' +
      '<div id="pane"><div id="contents"></div></div><script>(' +
      nativeInputFixture.toString() + ')()</script>');
  } else if (pathname === "/focus") {
    res.setHeader("Content-Type", "text/html");
    res.end("<!doctype html><title>Background focus</title>");
  } else if (/^\/(?:baseline|pipe|again)$/.test(pathname)) {
    const label = pathname.slice(1);
    requests.set(label, Object.fromEntries(
      ["user-agent", "accept", "accept-encoding", "accept-language", "sec-fetch-dest", "sec-fetch-mode"]
        .map(key => [key, req.headers[key]])
    ));
    res.setHeader("Content-Type", "text/html; charset=utf-8");
    res.end('<!doctype html><meta charset="utf-8"><title>Firefox identity fixture</title>' +
      '<style>body {height:200vh} #entry,#finish {position:absolute;left:48px;width:170px;height:42px}' +
      '#entry {top:86px} #finish {top:160px}</style>' +
      '<input id="entry"><button id="finish">Finish</button>' +
      "<script>(" + fixture.toString() + ")(" + JSON.stringify(crossURL) + "," +
      JSON.stringify(label) + "," + (osReference || label !== "baseline") + ")</script>");
  } else {
    res.writeHead(404).end();
  }
}
// Different loopback hosts make this cross-site, not just cross-port.
const server = createServer(handleRequest).listen(0, "127.0.0.1");
const cross = createServer(handleRequest).listen(0, "127.0.0.2");
await Promise.all([once(server, "listening"), once(cross, "listening")]);
const base = "http://127.0.0.1:" + server.address().port;
crossURL = "http://127.0.0.2:" + cross.address().port + "/frame";

const profileRoot = await mkdtemp(join(tmpdir(), "af-stealth-"));
const browsers = new Set();
let diagnostics = "";
async function runBrowser(label, pipe) {
  const profile = join(profileRoot, label);
  await mkdir(profile);
  await writeFile(join(profile, "user.js"),
    'user_pref("browser.shell.checkDefaultBrowser", false);\n' +
    'user_pref("browser.startup.page", 0);\n' +
    'user_pref("browser.aboutwelcome.enabled", false);\n' +
    // In the disposable official-release reference only, keep the first-run
    // modal from consuming the XTEST input destined for the fixture.
    (osReference ? 'user_pref("termsofuse.bypassNotification", true);\n' : "") +
    'user_pref("startup.homepage_welcome_url", "");\n' +
    'user_pref("startup.homepage_welcome_url.additional", "");\n' +
    // Ensure the wheel and final click stay on the same target.
    'user_pref("general.smoothScroll", false);\n' +
    // The prefs Kanto's launcher sets when its host composites the page's layers.
    (!osReference && process.env.AGENTFOX_VIDEO_SOCKET && process.env.AGENTFOX_VIDEO_LAYERS === "1"
      ? 'user_pref("gfx.webrender.software", true);\n' +
        'user_pref("gfx.webrender.agentfox.layers", true);\n'
      : "")
  );
  const env = { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" };
  delete env.AGENTFOX_WEB_PUSH;
  delete env.AGENTFOX_DEBUG_ACCESS;
  if (headed) delete env.MOZ_HEADLESS;
  if (osReference) env.GDK_BACKEND = "x11";
  const child = spawn(resolve(binary), [
    "--no-remote", "--profile", profile,
    ...(headed ? ["--width", "1200", "--height", "800"] : ["--headless"]),
    ...(pipe ? ["--webdriver-bidi-pipe", "about:blank"] : [base + "/" + label]),
  ], { env, stdio: ["ignore", "ignore", "pipe", ...(pipe ? ["pipe", "pipe"] : [])] });
  browsers.add(child);
  // Keep recent browser stderr without flooding the build log on success.
  child.stderr.on("data", chunk => { diagnostics = (diagnostics + chunk).slice(-16000); });
  child.on("error", error => { diagnostics += "\n" + error.message; });
  return child;
}

async function stop(child) {
  if (child.exitCode === null && child.signalCode === null && child.pid) {
    const closed = once(child, "exit");
    child.kill("SIGTERM");
    const timeout = setTimeout(() => child.kill("SIGKILL"), 4000);
    try {
      await closed;
    } finally {
      clearTimeout(timeout);
    }
  }
  browsers.delete(child);
}

function connect(child) {
  let buffer = Buffer.alloc(0);
  let nextId = 0;
  const waiters = new Map();
  child.stdio[4].on("data", chunk => {
    buffer = Buffer.concat([buffer, chunk]);
    for (;;) {
      const nul = buffer.indexOf(0);
      if (nul === -1) break;
      const message = JSON.parse(buffer.subarray(0, nul));
      buffer = buffer.subarray(nul + 1);
      waiters.get(message.id)?.(message);
    }
  });
  child.stdio[3].on("error", () => {}); // Calls fail through their write callbacks.
  return (method, params = {}) => new Promise((resolveCall, reject) => {
    const id = ++nextId;
    const timer = setTimeout(() => {
      waiters.delete(id);
      reject(new Error("BiDi timeout: " + method));
    }, 25_000);
    waiters.set(id, reply => {
      clearTimeout(timer);
      waiters.delete(id);
      if (reply.type === "error") reject(new Error(method + ": " + JSON.stringify(reply)));
      else resolveCall(reply.result);
    });
    child.stdio[3].write(JSON.stringify({ id, method, params }) + "\0", error => {
      if (!error) return;
      clearTimeout(timer);
      waiters.delete(id);
      reject(error);
    });
  });
}

async function collect(label) {
  for (let i = 0; i < 250; i++) {
    const result = reports.get(label)?.shift();
    if (result) return result;
    await sleep(100);
  }
  throw new Error("fixture did not send " + label + " (queued reports: " + JSON.stringify([...reports.keys()]) + ")");
}

function assertIdentity(report, baseline) {
  const { realms, geometry } = report;
  assert.equal(report.webdriver, false);
  assert.equal(report.hasWebdriver, true);
  for (const frame of ["same", "cross"]) {
    assert.deepEqual(realms[frame], { webdriver: false, hasWebdriver: true }, frame);
  }
  for (const worker of ["worker", "sharedWorker", "serviceWorker"]) {
    assert.deepEqual(realms[worker], { webdriver: null, hasWebdriver: false }, worker);
  }
  assert.deepEqual(report.globals.filter(key => !baseline.globals.includes(key)), [], "extra page globals");
  assert.deepEqual(baseline.globals.filter(key => !report.globals.includes(key)), [], "missing page globals");
  assert.deepEqual(report.navigatorPrototype, baseline.navigatorPrototype);
  assert.deepEqual(report.native, baseline.native);
  assert(report.native.every(source => source.includes("[native code]")), JSON.stringify(report.native));
  assert.deepEqual(report.stack.map(frame => frame.replace(/\/(?:baseline|pipe|again):/, "/page:")),
    baseline.stack.map(frame => frame.replace("/baseline:", "/page:")));
  assert(!report.stack.some(frame => /debugger eval code|chrome:\/\/remote/i.test(frame)));
  assert.equal(report.popupBlocked, true, "popup without user activation was allowed");
  assert.equal(report.dump, baseline.dump, "test-only dump function unexpectedly exposed");
  assert.deepEqual(report.permissions, ["prompt", "prompt", "prompt"]);
  assert.equal(report.notification, "default");
  assert.equal(report.push, "function");
  assert(Number.isFinite(geometry.devicePixelRatio) && geometry.devicePixelRatio > 0, JSON.stringify(geometry));
  const { screen, outerWidth, outerHeight, innerWidth, innerHeight } = geometry;
  assert(screen.width > 0 && screen.height > 0 && screen.availHeight > 0 &&
    screen.availHeight <= screen.height && screen.availWidth <= screen.width, JSON.stringify(geometry));
  if (headed) {
    assert(outerWidth < screen.width && outerHeight < screen.height, JSON.stringify(geometry));
    assert(outerWidth >= innerWidth && outerHeight > innerHeight, JSON.stringify(geometry));
    assert.deepEqual(geometry.screen, baseline.geometry.screen);
    assert.equal(geometry.devicePixelRatio, baseline.geometry.devicePixelRatio);
  }
}

function assertInput(report, os) {
  const { events, value } = report;
  const pick = (type, target = "entry") => events.find(event => event.type === type && event.target === target);
  assert.equal(value, "a");
  assert(events.length && events.every(event => event.trusted && Number.isFinite(event.time)), JSON.stringify(events));
  for (const type of ["pointerover", "pointerenter", "pointermove", "pointerdown", "pointerup",
    "mouseover", "mouseenter", "mousemove", "mousedown", "mouseup", "click",
    "focus", "focusin", "keydown", "keypress", "keyup", "wheel", "blur", "focusout"]) {
    assert(pick(type), "missing " + type + ": " + JSON.stringify(events));
  }
  const order = types => {
    const indices = types.map(type => events.indexOf(pick(type)));
    assert(indices.every((index, i) => i === 0 || indices[i - 1] < index), JSON.stringify(types));
  };
  order(["pointerover", "pointerenter", "pointermove", "pointerdown", "mousedown", "focus",
    "focusin", "pointerup", "mouseup", "click", "keydown", "keypress", "keyup", "wheel", "blur", "focusout"]);
  order(["mouseover", "mouseenter", "mousemove"]);
  const move = pick("mousemove");
  assert.equal(move.detail, 0, "mousemove carried a click count");
  for (const [type, buttons, pressure] of [["pointerdown", 1, 0.5], ["pointerup", 0, 0], ["pointermove", 0, 0]]) {
    const event = pick(type);
    assert.deepEqual(
      [event.mozInputSource, event.pointerType, event.pressure, event.width, event.height, event.tiltX,
        event.tiltY, event.buttons, event.isPrimary],
      [1, "mouse", pressure, 1, 1, 0, 0, buttons, true], JSON.stringify(event));
    assert.equal(event.pointerId, pick("pointerdown").pointerId);
    assert(Array.isArray(event.coalesced));
  }
  for (const type of ["mousedown", "mouseup", "click"]) {
    const event = pick(type);
    assert.equal(event.button, 0, JSON.stringify(event));
    assert.equal(event.which, 1, JSON.stringify(event));
    assert.equal(event.detail, 1, JSON.stringify(event));
    assert(Math.abs(event.screenX - event.clientX - event.innerScreenX) <= 2 &&
      Math.abs(event.screenY - event.clientY - event.innerScreenY) <= 2, JSON.stringify(event));
  }
  for (const type of ["keydown", "keyup"]) {
    const event = pick(type);
    assert.equal(event.documentFocused, true, "the active tab received " + type + " without document focus");
    assert.deepEqual([event.key, event.code, event.keyCode, event.location, event.repeat],
      ["a", "KeyA", 65, 0, false], JSON.stringify(event));
  }
  const wheel = pick("wheel");
  assert.equal(wheel.deltaX, 0);
  assert.equal(wheel.deltaMode, os ? 1 : 0, JSON.stringify(wheel));
  if (os) assert(wheel.deltaY < 0, JSON.stringify(wheel));
  else assert.equal(wheel.deltaY, -120, JSON.stringify(wheel));
  return events;
}

try {
  const browser = await runBrowser("baseline", false);
  const baseline = await collect("baseline");
  if (osReference) {
    const { mozInnerScreenX: x, mozInnerScreenY: y, devicePixelRatio: dpr } = baseline.geometry;
    const helper = fileURLToPath(new URL("./stealth-x11-input.py", import.meta.url));
    await promisify(execFile)("python3", [helper, String(x), String(y), String(dpr)]);
    console.log(JSON.stringify({ reference: baseline, events: assertInput(await collect("baseline"), true) }));
  } else {
    await stop(browser);
    const call = connect(await runBrowser("pipe", true));
    await call("session.new", { capabilities: { alwaysMatch: {} } });
    const { context } = (await call("browsingContext.getTree")).contexts[0];
    const navigate = (id, label) => call("browsingContext.navigate", {
      context: id, url: base + "/" + label, wait: "complete",
    });
    const evaluate = async (id, expression) => {
      const response = await call("script.evaluate", { target: { context: id }, expression, awaitPromise: false });
      assert.equal(response.type, "success", JSON.stringify(response));
      return response.result.value;
    };

    const focusState = id => evaluate(id, "document.visibilityState + ':' + document.hasFocus()");
    const assertActiveFocus = async id => {
      // Chrome-to-content focus propagates on the normal actor IPC path.
      let state;
      for (let i = 0; i < 50; i++) {
        state = await focusState(id);
        if (state === "visible:true") return;
        await sleep(50);
      }
      assert.equal(state, "visible:true", "activated tab did not receive document focus");
    };

    await navigate(context, "pipe");
    const report = await collect("pipe");
    assertIdentity(report, baseline);
    assert.deepEqual(requests.get("pipe"), requests.get("baseline"), "local navigation request header changes");
    const background = (await call("browsingContext.create", { type: "tab", background: true })).context;
    await navigate(background, "focus");
    assert.equal(await focusState(background), "hidden:false");
    await call("browsingContext.activate", { context: background });
    await assertActiveFocus(background);
    assert.equal(await focusState(context), "hidden:false", "deactivated tab retained focus");
    await call("browsingContext.activate", { context });
    await assertActiveFocus(context);
    await call("browsingContext.close", { context: background });
    const perform = (type, actions) => call("input.performActions", {
      context, actions: [{ type, id: type, ...(type === "pointer" && { parameters: { pointerType: "mouse" } }), actions }],
    });
    const move = (x, y) => ({ type: "pointerMove", origin: "viewport", x, y, duration: 0 });
    const click = [{ type: "pointerDown", button: 0 }, { type: "pointerUp", button: 0 }];
    await perform("pointer", [move(20, 55), move(85, 110), move(100, 115), ...click]);
    assert.equal(await evaluate(context, "document.hasFocus() + ':' + document.activeElement.id"),
      "true:entry", "trusted click did not focus the input in the active tab");
    await perform("key", [{ type: "keyDown", value: "a" }, { type: "keyUp", value: "a" }]);
    await perform("wheel", [{ type: "scroll", origin: "viewport", x: 100, y: 115, deltaX: 0, deltaY: -120, duration: 0 }]);
    await perform("pointer", [move(90, 180), ...click]);
    const events = assertInput(await collect("pipe"), false);
    await call("input.releaseActions", { context });
    await navigate(context, "again");
    assertIdentity(await collect("again"), baseline);
    await navigate(context, "native-input");
    const take = async () => JSON.parse(await evaluate(context, "JSON.stringify(nativeInputEvents.splice(0))"));
    const sanity = records => {
      assert(records.length);
      for (const e of records) {
        assert(e.trusted && e.time > 0 && e.now >= e.time - 2 && e.now - e.time < 1000,
          JSON.stringify(e));
      }
    };
    await perform("pointer", [move(30, 60)]);
    await take();
    const samples = Array.from({ length: 48 }, (_, i) => {
      const progress = (i + 1) / 48;
      return [Math.round(40 + 390 * progress ** 2 * (3 - 2 * progress)),
        Math.round(60 + 26 * Math.sin(progress * Math.PI))];
    });
    await evaluate(context, "window.nativeInputBusyMs = 60");
    await perform("pointer", [{
      ...move(...samples.at(-1)), duration: 8 * samples.length, "agentfox:samples": samples,
    }]);
    const motion = (await take()).filter(e => e.type === "pointermove");
    sanity(motion);
    assert(motion.some(e => e.samples.length > 1), JSON.stringify(motion));
    const times = motion.flatMap(e => e.samples);
    const intervals = times.slice(1).map((time, i) => time - times[i]);
    assert(intervals.every(interval => interval >= 0), JSON.stringify(times));
    const median = [...intervals].sort((a, b) => a - b)[Math.floor(intervals.length / 2)];
    assert(median >= 5 && median <= 12, JSON.stringify(intervals));

    await perform("pointer", [...click, ...click]);
    const double = (await take()).find(e => e.type === "dblclick");
    assert(double?.trusted && double.detail === 2, JSON.stringify(double));

    const scroll = (device, deltaY) => ({
      type: "scroll", origin: "viewport", x: 200, y: 120, deltaX: 0, deltaY,
      duration: 0, "agentfox:device": device,
    });
    const readThroughScroll = async () => {
      const records = await take();
      assert(records.some(e => e.type === "wheel"), "action resolved before wheel reached content");
      for (let i = 0; i < 50 && !records.some(e => e.type === "scroll"); i++) {
        await sleep(20);
        records.push(...await take());
      }
      // With passive listeners APZ may scroll (and content may observe the
      // scroll) before the wheel DOM event is dispatched, as with hardware
      // input. The scroll must still follow the wheel's input time.
      const wheel = records.find(e => e.type === "wheel");
      const scrolled = records.find(e => e.type === "scroll");
      assert(scrolled.time >= wheel.time, JSON.stringify(records));
      return records;
    };
    await perform("wheel", [scroll("mouse", 2)]);
    const mouse = await readThroughScroll();
    sanity(mouse);
    // GTK maps one notch to 3 lines, and stock GTK builds then apply
    // mousewheel.system_scroll_override.vertical.factor=200: 6 lines per notch,
    // matching the stock Xvfb/XTEST reference (-6 for one up-notch).
    assert.deepEqual(mouse.filter(e => e.type === "wheel").map(e => [e.mode, e.dy, e.legacy]),
      [[1, 6, -120], [1, 6, -120]], JSON.stringify(mouse));
    for (const type of ["DOMMouseScroll", "MozMousePixelScroll"]) {
      assert.equal(mouse.filter(e => e.type === type).length, 2, JSON.stringify(mouse));
    }
    // Keep any late scroll notification from the mouse out of the pan trace.
    await sleep(100);
    await take();
    await perform("wheel", [scroll("touchpad", 48)]);
    const pan = await readThroughScroll();
    sanity(pan);
    const panWheels = pan.filter(e => e.type === "wheel");
    assert(panWheels.length >= 2, JSON.stringify(pan));
    assert(panWheels.every(e => e.mode === 0), JSON.stringify(pan));
    assert(Math.abs(panWheels.reduce((sum, e) => sum + e.dy, 0) - 48) <= 1, JSON.stringify(pan));
    console.log(JSON.stringify({ nativeInput: { headed, coalesced: motion.map(e => e.samples.length),
      medianMs: median, intervals, mouse, pan, double } }));
    console.log(JSON.stringify({ headed, report, events }));
  }
} catch (error) {
  console.error(diagnostics);
  throw error;
} finally {
  await Promise.all([...browsers].map(stop));
  await rm(profileRoot, { recursive: true, force: true });
  await Promise.all([server, cross].map(instance => {
    instance.closeAllConnections();
    return new Promise(resolveClose => instance.close(resolveClose));
  }));
}
