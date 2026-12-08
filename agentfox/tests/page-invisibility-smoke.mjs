#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ??
  new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "set AGENTFOX_ENGINE_BROWSER to a patched Firefox");
assert(existsSync(agent), "set AGENTFOX_BIN to a built AgentFox binary");

const humanize = process.env.AGENTFOX_SMOKE_HUMANIZE ?? "0";

const page = `<!doctype html><title>Page trace fixture</title>
<style>
  body { height: 200vh; }
  #shell { visibility:hidden; }
  fixture-input { display:block; min-height:20px; }
  #scroller { height:60px; overflow:auto; }
  #scroller div { height:300px; }
</style>
<body class="has-cookie-banner">
<main id="fixture">
  <h1>Quiet observation</h1>
  <button id="action">Do action</button>
  <input id="text" value="initial">
  <output id="result">before</output>
  <fixture-input id="custom" role="textbox" aria-label="Custom value" disabled></fixture-input>
</main>
<div id="mutationJournal" hidden></div>
<div id="clickObservation" hidden></div>
<div id="captureState" hidden></div>
<button id="fallback-consent">Accept all</button>
<button id="cookie-banner">Accept cookies</button>
<div id="shell" style="visibility:hidden"><div id="scroller"><div>${"hidden copy ".repeat(12)}</div></div></div>
<iframe id="same-frame" src="/same-frame"></iframe>
<iframe id="cross-frame" src="CROSS_FRAME_URL"></iframe>
<script>
  (() => {
    customElements.define('fixture-input', class extends HTMLElement {
      #value = 'initial custom';
      get value() { return this.#value; }
      set value(next) { this.#value = next; }
    });
    const trace = { hooks: [], events: [], mutations: [] };
    const query = Document.prototype.querySelector;
    const queryAll = Document.prototype.querySelectorAll;
    const selection = Window.prototype.getSelection || window.getSelection;
    const keys = Reflect.ownKeys;
    const sortKeys = object => keys(object).map(String).sort();
    const action = query.call(document, '#action');
    const text = query.call(document, '#text');
    const result = query.call(document, '#result');
    const fixture = query.call(document, '#fixture');
    const banner = query.call(document, '#cookie-banner');
    const shell = query.call(document, '#shell');
    const namedElements = new Map(['mutationJournal','clickObservation','captureState']
      .map(key => [key, query.call(document, '#' + key)]));
    action.fixtureExpando = 'main world only';
    action.addEventListener('click', () => { result.textContent = 'after'; });
    banner.addEventListener('click', () => { throw new Error('Capture must not consent'); });

    const observe = records => {
      for (const record of records) trace.mutations.push({
        kind: record.type, target: record.target.id || record.target.nodeName, attribute: record.attributeName,
      });
    };
    const observer = new MutationObserver(observe);
    observer.observe(document, {subtree:true, childList:true, characterData:true, attributes:true});
    const eventTypes = ('pointermove mousemove mouseover mouseout mouseenter mouseleave pointerover ' +
      'pointerout pointerenter pointerleave pointerdown pointerup mousedown mouseup click ' +
      'focus focusin blur focusout scroll wheel selectionchange select keydown keypress keyup ' +
      'beforeinput input change resize error unhandledrejection').split(' ');
    for (const type of eventTypes) addEventListener(type, event => trace.events.push({
      type, trusted:event.isTrusted, target:event.target?.id || event.target?.nodeName || '',
      x:event.clientX, y:event.clientY,
    }), true);

    const hook = (object, property) => {
      const original = Object.getOwnPropertyDescriptor(object, property);
      if (!original || !original.configurable) return;
      if (typeof original.value === 'function') {
        Object.defineProperty(object, property, {...original, value(...args) {
          trace.hooks.push(property);
          return Reflect.apply(original.value, this, args);
        }});
      } else if (original.get) {
        Object.defineProperty(object, property, {...original, get() {
          trace.hooks.push(property);
          return Reflect.apply(original.get, this, []);
        }});
      }
    };
    for (const name of ['querySelector','querySelectorAll','elementFromPoint','getElementById'])
      hook(Document.prototype, name);
    for (const name of ['querySelector','querySelectorAll','getBoundingClientRect','getAttribute',
      'setAttribute','removeAttribute','scrollIntoView']) hook(Element.prototype, name);
    for (const name of ['focus','blur','innerText']) hook(HTMLElement.prototype, name);
    hook(HTMLInputElement.prototype, 'value');
    hook(EventTarget.prototype, 'addEventListener');
    hook(EventTarget.prototype, 'removeEventListener');
    for (const name of ['getComputedStyle','scrollTo','MutationObserver']) {
      if (name === 'MutationObserver') {
        const real = window.MutationObserver;
        window.MutationObserver = class extends real {
          constructor(...args) { trace.hooks.push(name); super(...args); }
        };
      } else hook(window, name);
    }
    for (const name of ['log','warn','error']) hook(console, name);

    const tracked = [document, fixture, action, text, result];
    let watched;
    window.readFixtureTrace = () => {
      observe(observer.takeRecords());
      return {
        ...trace,
        addedKeys: [window, ...tracked].flatMap((value,i) =>
          sortKeys(value).filter(key => !watched[i].includes(key))),
        agentKeys: [window, ...tracked].flatMap(sortKeys)
          .filter(key => /agentfox|mutationJournal|clickObservation|captureState/i.test(key)
            && (!namedElements.has(key) || window[key] !== namedElements.get(key))),
        x:scrollX, y:scrollY, focus:document.activeElement?.id || '',
        selection:selection.call(window).toString(),
      };
    };
    window.clearFixtureTrace = () => {
      observer.takeRecords();
      for (const list of Object.values(trace)) list.length = 0;
    };
    window.fixtureLayoutState = () => ({
      shell: shell.style.cssText, banner: banner.style.cssText,
      scrollY, innerWidth, innerHeight,
      marks: queryAll.call(document, '[data-agentfox-force-revealed],[data-agentfox-scroll-target],[data-agentfox-force-visible-text]').length,
    });
    watched = [window, ...tracked].map(sortKeys);
  })();
</script>`;

const listen = server => new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen(0, "127.0.0.1", resolve);
});
const cross = createServer((_request, response) => {
  response.setHeader("content-type", "text/html");
  response.end("<title>Cross-origin child</title><main>cross frame</main>");
});
await listen(cross);
const crossUrl = `http://127.0.0.1:${cross.address().port}/`;
const fixture = createServer((request, response) => {
  response.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" });
  switch (request.url) {
    case "/same-frame":
      response.end("<title>Same-origin child</title><main>same frame</main>");
      break;
    case "/interstitial":
      response.end('<title>Interstitial</title><script>setTimeout(() => location.replace("/final"), 250)</script>');
      break;
    case "/final":
      response.end('<title>Final capture</title><body class="has-cookie-banner" style="height:200vh"><button>Accept all</button><button id="cookie-final">Accept cookies</button></body>');
      break;
    case "/sticky":
      response.end(`<title>Sticky input</title>
        <style>body{margin:0;height:3200px}header{position:sticky;top:0;height:80px;background:#abc;z-index:2}
        #sticky-target{display:block;margin-top:700px}#disabled-target{display:block;margin-top:1800px}</style>
        <header>Sticky header</header><button id="sticky-target">Click behind header</button>
        <button id="disabled-target" disabled>Disabled offscreen</button>
        <script>window.clicks=0; document.addEventListener('click', e => {
          if (e.isTrusted && e.target.id === 'sticky-target') clicks++;
        });</script>`);
      break;
    default:
      response.end(page.replace("CROSS_FRAME_URL", crossUrl));
  }
});
await listen(fixture);
const origin = `http://127.0.0.1:${fixture.address().port}`;
const portProbe = createServer();
await listen(portProbe);
const port = portProbe.address().port;
await new Promise(resolve => portProbe.close(resolve));

const root = mkdtempSync(join(tmpdir(), "agentfox-page-traces-"));
const base = `http://127.0.0.1:${port}`;
const child = spawn(agent, ["daemon"], { env: {
  ...process.env,
  AGENTFOX_BACKEND: "native-bidi-v2",
  AGENTFOX_ENGINE_BROWSER: browser,
  AGENTFOX_ENGINE_RENDER_MODE: process.env.AGENTFOX_SMOKE_RENDER_MODE ?? "native-headless",
  AGENTFOX_HOST: "127.0.0.1",
  AGENTFOX_PORT: String(port),
  AGENTFOX_STATE_DIR: root,
  AGENTFOX_HUMANIZE: humanize,
  AGENTFOX_TIMEOUT: "30",
}, stdio: ["ignore", "ignore", "pipe"] });
let stderr = "";
child.stderr.on("data", data => { stderr += data; });
const exited = once(child, "exit");
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
async function command(name, payload = {}) {
  const response = await fetch(`${base}/command`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ session: "traces", command: name, payload }),
    signal: AbortSignal.timeout(35_000),
  });
  const value = await response.json();
  assert.equal(response.status, 200, `${name}: ${JSON.stringify(value)}`);
  return value;
}
const evaluate = async expression => (await command("eval", { expression })).value;
const trace = () => evaluate("readFixtureTrace()");
const clear = () => evaluate("clearFixtureTrace()");
const assertNoHooks = state => {
  assert.deepEqual(state.hooks, [], JSON.stringify(state));
  assert.deepEqual(state.addedKeys, [], JSON.stringify(state));
  assert.deepEqual(state.agentKeys, [], JSON.stringify(state));
};
const pointer = /^(pointer(move|over|out|enter|leave|down|up)|mouse(move|over|out|enter|leave|down|up)|click)$/;
const assertEvents = (state, permitted) => {
  for (const event of state.events) {
    assert(event.trusted && (permitted.has(event.type) || pointer.test(event.type)),
      `unexpected event: ${JSON.stringify(event)}`);
  }
};

try {
  const deadline = Date.now() + 15_000;
  while (true) {
    if (child.exitCode !== null || Date.now() >= deadline) throw new Error(stderr || "daemon unavailable");
    try { if ((await fetch(`${base}/health`)).ok) break; } catch {}
    await sleep(50);
  }
  await command("open", { url: origin });
  assertNoHooks(await trace());
  await clear();
  const before = await trace();
  const snapshot = await command("snapshot", { interactive: true });
  assert(snapshot.elements.some(element => element.name === "Do action"));
  assert.equal((await command("get", { kind: "text", selector: "h1" })).value, "Quiet observation");
  assert.equal((await command("get", { kind: "value", selector: "#text" })).value, "initial");
  assert.equal((await command("get", { kind: "count", selector: "#action" })).value, 1);
  const found = await command("find", { kind: "button", query: "Do action" });
  assert.equal(found.value, "Do action");
  const node = await command("dom", { action: "query", target: "#fixture", selector: "#action" });
  assert(node.value.ref, JSON.stringify(node));
  await command("screenshot", { path: join(root, "quiet.png") });
  await command("screenshot", { selector: node.value.ref, path: join(root, "node.png") });
  assert.deepEqual(await trace(), before, "observation affected the fixture");

  assert.equal((await command("dom", { action: "get", target: node.value.ref, property: "fixtureExpando" })).value,
    "main world only");
  assertNoHooks(await trace());
  assert.equal((await command("get", { kind: "value", selector: "#custom" })).value, "initial custom");
  assert.equal((await command("dom", { action: "get", target: "#custom", property: "value" })).value,
    "initial custom");
  await command("dom", { action: "set-value", target: "#custom", value: "updated custom" });
  assert.equal((await command("get", { kind: "value", selector: "#custom" })).value, "updated custom");
  const custom = (await command("snapshot", { selector: "#fixture", interactive: true })).elements
    .find(element => element.selector === "#custom");
  assert.equal(custom?.states.disabled, true);
  for (const [selector, title] of [["#same-frame", "Same-origin child"], ["#cross-frame", "Cross-origin child"]]) {
    await command("frame", { target: selector });
    assert.equal((await command("get", { kind: "title" })).value, title);
    await command("frame", { target: "top" });
  }
  assert.deepEqual(await trace(), before, "custom value and frame operations triggered unrelated page hooks");
  // The snapshot above starts a new ref generation, so resolve the button again.
  const actionRef = (await command("dom", { action: "query", target: "#fixture", selector: "#action" })).value.ref;
  assert(actionRef);
  const click = await command("click", { selector: actionRef });
  assert(humanize === "0" ? click.humanizedPoints === 1 : click.humanizedPoints > 1);
  assert(click.changes?.some(change => change.selector === "#result" && change.text === "after"), JSON.stringify(click));
  const afterClick = await trace();
  assertNoHooks(afterClick);
  assertEvents(afterClick, new Set(["focus", "focusin"]));
  assert.equal(afterClick.events.filter(event => event.type === "click" && event.target === "action").length, 1);
  assert.deepEqual(afterClick.mutations, [{ kind:"childList", target:"result", attribute:null }]);

  for (const [action, value, expected] of [["fill", "hello", "hello"], ["type", "!", "hello!"]]) {
    // The command uses a real click to place the caret; position the narrow
    // text values at the left edge so clicking the input center lands at end.
    await clear();
    await command(action, { selector: "#text", text: value });
    assert.equal((await command("get", { kind:"value", selector:"#text" })).value, expected);
    const input = await trace();
    assertNoHooks(input);
    assertEvents(input, new Set(["focus","focusin","blur","focusout","selectionchange","select",
      "keydown","keypress","keyup","beforeinput","input","change"]));
    assert(input.events.some(event => event.type === "input" && event.target === "text"));
    assert.deepEqual(input.mutations, []);
    assert.equal(input.y, before.y);
  }

  const initialCaptureState = await evaluate("fixtureLayoutState()");
  const capture = await command("website-scroll-snapshot", {
    path: join(root, "packed.png"), steps: 1, tail_frames: 0, asset_wait_ms: 0,
    delay_ms: 0, viewport_width: 640, viewport_height: 420, sync_viewport: true,
    dismiss_cookie_banners: true, force_reveal_hidden: true, overview: false,
  });
  assert(capture.force_reveal.revealed && capture.cookie_banner.hidden, JSON.stringify(capture));
  assert.deepEqual(await evaluate("fixtureLayoutState()"), initialCaptureState);
  assertNoHooks(await trace());
  const interstitialCapture = await command("website-scroll-snapshot", {
    url: `${origin}/interstitial`,
    path: join(root, "after-redirect.png"),
    initial_wait_ms: 1200, steps: 1, tail_frames: 0,
    asset_wait_ms: 0, delay_ms: 0, dismiss_cookie_banners: true, overview: false,
  });
  const finalManifest = JSON.parse(readFileSync(interstitialCapture.manifest, "utf8"));
  assert.equal(finalManifest.url, `${origin}/final`);
  assert.equal(interstitialCapture.cookie_banner.label, "Accept cookies");
  assert.equal(await evaluate("document.body.style.visibility"), "");
  assert.equal(await evaluate("document.querySelector('#cookie-final').style.visibility"), "");

  await command("navigate", { url: `${origin}/sticky` });
  await evaluate("window.scrollTo(0,750)");
  await command("click", { selector: "#sticky-target" });
  assert.equal(await evaluate("clicks"), 1, "sticky header swallowed the click");
  await command("hover", { selector: "#disabled-target" });
  await evaluate("window.scrollTo(0,0)");
  await command("scrollintoview", { selector: "#disabled-target" });
  assert((await evaluate("scrollY")) > 0, "disabled target was not revealed");
  console.log(`Page isolation passed (AGENTFOX_HUMANIZE=${humanize})`);
} finally {
  await fetch(`${base}/sessions`, { method: "DELETE", signal: AbortSignal.timeout(10_000) }).catch(() => {});
  child.kill("SIGTERM");
  const forceQuit = setTimeout(() => child.kill("SIGKILL"), 5000);
  await exited.catch(() => {});
  clearTimeout(forceQuit);
  await Promise.all([fixture, cross].map(server => new Promise(resolve => server.close(resolve))));
  rmSync(root, { recursive: true, force: true });
}
