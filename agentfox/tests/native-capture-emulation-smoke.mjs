#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser && existsSync(browser), "usage: tests/native-capture-emulation-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(agent), `agent does not exist: ${agent}`);

const requestHeaders = [];
const crossFixture = createServer((request, response) => {
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html; charset=utf-8" });
  response.end(`<!doctype html><title>Cross capture</title><style>body{margin:0}section{height:280px;background:#acf}</style><h1>cross</h1><section></section><section></section><section></section>`);
});
await new Promise((resolve, reject) => { crossFixture.once("error", reject); crossFixture.listen(0, "127.0.0.1", resolve); });
const crossOrigin = `http://127.0.0.1:${crossFixture.address().port}`;

const fixture = createServer((request, response) => {
  requestHeaders.push(request.headers);
  response.writeHead(200, { "cache-control": "no-store", "content-type": "text/html; charset=utf-8" });
  if (request.url?.startsWith("/echo")) {
    response.end(`<!doctype html><body>${request.headers["x-agentfox-test"] ?? "none"}</body>`);
    return;
  }
  if (request.url?.startsWith("/hidden")) {
    response.end(`<!doctype html><title>Hidden capture</title><div style="visibility:hidden">This deliberately hidden application shell contains enough text to qualify for opt-in capture recovery and prove that the selected nested scroll target moves.<div style="height:180px;overflow-y:auto"><div style="height:900px;background:#ace">hidden content</div></div></div>`);
    return;
  }
  if (request.url?.startsWith("/inactive-video")) {
    response.end(`<!doctype html><title>Inactive video</title><style>video{display:block;width:200px;height:100px}</style><video></video>`);
    return;
  }
  response.end(`<!doctype html><title>Capture fixture</title><style>body{margin:0}iframe{width:360px;height:180px;border:0}section{height:340px;background:#fea}#cookie{position:fixed;top:4px;left:4px;z-index:9}</style><button id="cookie" onclick="document.body.dataset.cookieTrusted=event.isTrusted;this.remove()">Accept all</button><iframe id="cross" src="${crossOrigin}/"></iframe><section></section><section></section><section></section>`);
});
await new Promise((resolve, reject) => { fixture.once("error", reject); fixture.listen(0, "127.0.0.1", resolve); });
const origin = `http://127.0.0.1:${fixture.address().port}`;

const roots = new Set();
const daemons = new Set();
const cgroupRoot = process.env.AGENTFOX_CGROUP_ROOT ?? `/sys/fs/cgroup/user.slice/user-${process.getuid()}.slice/user@${process.getuid()}.service/app.slice`;
function cgroups() {
  try { return readdirSync(cgroupRoot).filter(name => name.startsWith("agentfox-") && name.endsWith(".scope")).sort(); } catch { return []; }
}
const baselineCgroups = cgroups();
async function freePort() {
  const server = createNetServer();
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
  const { port } = server.address();
  await new Promise(resolve => server.close(resolve));
  return port;
}
async function startDaemon(mode, name) {
  const state = mkdtempSync(join(tmpdir(), `agentfox-native-capture-${name}-`));
  chmodSync(state, 0o700);
  roots.add(state);
  const port = await freePort();
  const env = { ...process.env, AGENTFOX_BACKEND: "native-bidi-v2", AGENTFOX_ENGINE_BROWSER: browser, AGENTFOX_ENGINE_RENDER_MODE: mode, AGENTFOX_HOST: "127.0.0.1", AGENTFOX_PORT: String(port), AGENTFOX_STATE_DIR: state, AGENTFOX_TIMEOUT: "30" };
  const child = spawn(agent, ["daemon"], { env, stdio: ["ignore", "pipe", "pipe"] });
  daemons.add(child);
  let stdout = "", stderr = "";
  child.stdout.on("data", chunk => (stdout += chunk));
  child.stderr.on("data", chunk => (stderr += chunk));
  const daemon = { base: `http://127.0.0.1:${port}`, child, env, state, logs: () => ({ stdout, stderr }) };
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`daemon exited: ${JSON.stringify(daemon.logs())}`);
    try { const response = await fetch(`${daemon.base}/health`); if (response.ok) return daemon; } catch {}
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  throw new Error(`daemon startup timed out: ${JSON.stringify(daemon.logs())}`);
}
async function request(daemon, method, path, body, status = 200, signal) {
  const response = await fetch(`${daemon.base}${path}`, { method, headers: body === undefined ? undefined : { "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body), signal });
  const value = await response.json();
  assert.equal(response.status, status, JSON.stringify(value));
  return value;
}
function command(daemon, session, name, payload = {}, status = 200, signal) {
  return request(daemon, "POST", "/command", { session, command: name, payload }, status, signal);
}
function descendants(pid) {
  const found = new Set(), queue = [pid];
  while (queue.length) {
    const parent = queue.pop(); let text = "";
    try { text = readFileSync(`/proc/${parent}/task/${parent}/children`, "utf8"); } catch {}
    for (const value of text.trim().split(/\s+/).filter(Boolean)) { const child = Number(value); if (!found.has(child)) { found.add(child); queue.push(child); } }
  }
  return [...found];
}
async function waitGone(pids) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) { if (pids.every(pid => !existsSync(`/proc/${pid}`))) return; await new Promise(resolve => setTimeout(resolve, 50)); }
  assert.fail(`processes survived: ${pids.filter(pid => existsSync(`/proc/${pid}`))}`);
}
async function stopDaemon(daemon) {
  const pids = descendants(daemon.child.pid);
  daemon.child.kill("SIGTERM");
  const code = await new Promise((resolve, reject) => { const timer = setTimeout(() => { daemon.child.kill("SIGKILL"); reject(new Error(JSON.stringify(daemon.logs()))); }, 20_000); daemon.child.once("close", value => { clearTimeout(timer); resolve(value); }); });
  daemons.delete(daemon.child);
  assert.equal(code, 0, JSON.stringify(daemon.logs()));
  await waitGone(pids);
}
function assertPrivateFiles(root) {
  const walk = path => {
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      const child = join(path, entry.name);
      if (entry.isDirectory()) { assert.equal(statSync(child).mode & 0o777, 0o700, child); walk(child); }
      else if (entry.isFile()) assert.equal(statSync(child).mode & 0o777, 0o600, child);
    }
  };
  walk(root);
}
function runCli(daemon, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(agent, args, { env: daemon.env, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "", stderr = "";
    child.stdout.on("data", chunk => (stdout += chunk)); child.stderr.on("data", chunk => (stderr += chunk));
    child.once("close", code => code === 0 ? resolve(stdout) : reject(new Error(stderr || `CLI exited ${code}`)));
  });
}
async function mcpCapture(daemon, output) {
  const child = spawn(agent, ["mcp"], { env: daemon.env, stdio: ["pipe", "pipe", "pipe"] });
  let pending = "", stderr = ""; const responses = [];
  child.stderr.on("data", chunk => (stderr += chunk));
  child.stdout.on("data", chunk => { pending += chunk; for (;;) { const end = pending.indexOf("\n"); if (end < 0) break; const line = pending.slice(0, end).trim(); pending = pending.slice(end + 1); if (line) responses.push(JSON.parse(line)); } });
  const send = value => child.stdin.write(`${JSON.stringify(value)}\n`);
  send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "capture-smoke", version: "1" } } });
  send({ jsonrpc: "2.0", method: "notifications/initialized", params: {} });
  send({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "browser.act", arguments: { session: "capture", action: "pdf", path: join(output, "mcp.pdf") } } });
  send({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "browser.act", arguments: { session: "capture", action: "capture", path: join(output, "mcp.png"), options: { sync_viewport: false, steps: 1, tail_frames: 0, distance: 100, delay_ms: 0, asset_wait_ms: 0, frames_per_sheet: 4, overview: false } } } });
  const deadline = Date.now() + 30_000;
  while (responses.filter(value => value.id !== undefined).length < 3 && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 20));
  child.stdin.end();
  const code = await new Promise(resolve => child.once("close", resolve));
  assert.equal(code, 0, stderr);
  for (const id of [2, 3]) { const result = responses.find(value => value.id === id)?.result; assert(result && !result.isError, JSON.stringify(result)); }
}

async function runMode(mode, full) {
  const daemon = await startDaemon(mode, mode);
  const output = join(daemon.state, "outputs");
  mkdirSync(output, { mode: 0o700 });
  const browserPids = new Set();
  try {
    await command(daemon, "capture", "open", { url: origin });
    await command(daemon, "capture", "set", { kind: "viewport", width: 640, height: 360, scale: 1.25 });
    assert.deepEqual((await command(daemon, "capture", "get", { kind: "viewport" })).value, { width: 640, height: 360, scale: 1.25 });
    const jpeg = join(output, "viewport.jpg");
    await command(daemon, "capture", "screenshot", { path: jpeg, format: "jpeg", quality: 80 });
    assert.equal(readFileSync(jpeg).subarray(0, 2).toString("hex"), "ffd8");
    const full = join(output, "full.png");
    await command(daemon, "capture", "screenshot", { path: full, format: "png", full: true });
    assert.equal(readFileSync(full).subarray(0, 4).toString("hex"), "89504e47");
    const pdf = join(output, "page.pdf");
    await command(daemon, "capture", "pdf", { path: pdf, background: true });
    assert.equal(readFileSync(pdf).subarray(0, 5).toString(), "%PDF-");

    const packed = await command(daemon, "capture", "website-scroll-snapshot", { path: join(output, "packed.png"), viewport_width: 640, viewport_height: 360, sync_viewport: true, dismiss_cookie_banners: true, steps: 8, tail_frames: 1, distance: 180, delay_ms: 0, asset_wait_ms: 0, frames_per_sheet: 4, frame_format: "jpeg", frame_quality: 80, start_top: true });
    assert(packed.frame_count >= 3 && packed.captured_bytes > 0, JSON.stringify(packed));
    assert(packed.cookie_banner.hidden && !packed.cookie_banner.trusted, JSON.stringify(packed.cookie_banner));
    assert.equal((await command(daemon, "capture", "eval", { expression: "document.body.dataset.cookieTrusted ?? null" })).value, null);
    const manifest = JSON.parse(readFileSync(packed.manifest, "utf8"));
    assert(manifest.frames.some(frame => frame.y > 0), JSON.stringify(manifest.frames));

    await command(daemon, "capture", "navigate", { url: origin });
    await command(daemon, "capture", "frame", { target: "#cross" });
    const framePacked = await command(daemon, "capture", "website-scroll-snapshot", { path: join(output, "frame.png"), sync_viewport: false, steps: 6, tail_frames: 0, distance: 180, delay_ms: 0, asset_wait_ms: 0, frames_per_sheet: 8, overview: false });
    const frameManifest = JSON.parse(readFileSync(framePacked.manifest, "utf8"));
    assert.equal(frameManifest.url, `${crossOrigin}/`);
    assert(frameManifest.frames.some(frame => frame.y > 0), JSON.stringify(frameManifest.frames));
    await command(daemon, "capture", "pdf", { path: join(output, "frame.pdf") });
    await command(daemon, "capture", "frame", { target: "top" });

    if (full) {
      await command(daemon, "capture", "navigate", { url: `${origin}/inactive-video` });
      const inactiveVideo = await command(daemon, "capture", "website-scroll-snapshot", {
        path: join(output, "inactive-video.png"), sync_viewport: false, steps: 1,
        tail_frames: 0, distance: 1, delay_ms: 0, asset_wait_ms: 0,
        frames_per_sheet: 0, overview: false,
      });
      assert.equal(inactiveVideo.frames[0].assets.visibleVideos, 1);
      assert.equal(inactiveVideo.frames[0].assets.pendingVideos, 0);
      assert.deepEqual(inactiveVideo.asset_warnings, {
        failed_media: [], has_warnings: false, pending_frame_indices: [],
      });
      assert.equal(inactiveVideo.asset_warning_file, null);

      await command(daemon, "capture", "navigate", { url: `${origin}/hidden` });
      const hidden = await command(daemon, "capture", "website-scroll-snapshot", { path: join(output, "hidden.png"), sync_viewport: false, steps: 4, tail_frames: 0, distance: 120, delay_ms: 0, asset_wait_ms: 0, frames_per_sheet: 8, overview: false, force_reveal_hidden: true, start_top: true });
      assert(hidden.force_reveal.revealed, JSON.stringify(hidden.force_reveal));
      assert(hidden.frames.some(frame => (frame.target?.scrollTop ?? 0) > 0), JSON.stringify(hidden.frames));
      await command(daemon, "capture", "navigate", { url: origin });
      await command(daemon, "capture", "set", { kind: "geo", lat: 12.5, lng: 34.75 });
      assert.deepEqual((await command(daemon, "capture", "eval", { expression: "new Promise((resolve,reject)=>navigator.geolocation.getCurrentPosition(p=>resolve({lat:p.coords.latitude,lng:p.coords.longitude}),e=>reject(Error(e.message))))" })).value, { lat: 12.5, lng: 34.75 });
      await command(daemon, "capture", "set", { kind: "headers", headers: { "X-Agentfox-Test": "daemon" } });
      await command(daemon, "capture", "navigate", { url: `${origin}/echo` });
      assert.equal((await command(daemon, "capture", "get", { kind: "text", selector: "body" })).value, "daemon");
      assert.equal(requestHeaders.at(-1)["x-agentfox-test"], "daemon");
      await command(daemon, "capture", "set", { kind: "offline", enabled: true });
      const offlineResponse = await fetch(`${daemon.base}/command`, {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({
          session: "capture", command: "navigate",
          payload: { url: `${origin}/offline-${Date.now()}` },
        }),
      });
      assert.equal(offlineResponse.status, 500);
      const offlineError = await offlineResponse.json();
      assert.equal(offlineError.success, false);
      assert.equal(offlineError.error.code, "internal_error");
      assert.match(offlineError.error.message, /^BiDi browsingContext\.navigate: .*"error":"unknown error".*"message":"Error: NS_ERROR_OFFLINE"/);
      await command(daemon, "capture", "set", { kind: "offline", enabled: false });
      await command(daemon, "capture", "navigate", { url: origin });
      assert.equal((await command(daemon, "capture", "get", { kind: "title" })).value, "Capture fixture");

      const genericCapture = await command(daemon, "capture-url-new", "website-scroll-snapshot", {
        url: `${origin}/hidden`, path: join(output, "generic-url.png"), viewport_width: 640,
        viewport_height: 360, steps: 1, tail_frames: 0, distance: 1, delay_ms: 0,
        asset_wait_ms: 0, frames_per_sheet: 0, overview: false, start_top: true,
      });
      assert.equal(JSON.parse(readFileSync(genericCapture.manifest, "utf8")).url, `${origin}/hidden`);
      assert.equal((await command(daemon, "capture-url-new", "get", { kind: "url" })).value, `${origin}/hidden`);
      await command(daemon, "capture", "set", { kind: "media", scheme: "dark" }, 400);
      await command(daemon, "capture", "set", { kind: "device", name: "phone" }, 400);

      await runCli(daemon, ["--session", "capture", "pdf", join(output, "cli.pdf")]);
      const cliCapture = join(output, "cli-capture");
      await runCli(daemon, ["--session", "capture", "scroll-packed-snapshot", "--output-dir", cliCapture, "--viewport", "640x360", "--steps", "2", "--tail-frames", "0", "--distance", "160", "--delay", "0", "--asset-wait", "0", "--frames-per-sheet", "4", "--no-overview"]);
      assert(JSON.parse(readFileSync(join(cliCapture, "manifest.json"), "utf8")).frame_count >= 1);
      const cliUrlCapture = join(output, "cli-url-capture");
      await runCli(daemon, ["--session", "cli-url-new", "scroll-packed-snapshot", "--url", `${origin}/hidden`, "--output-dir", cliUrlCapture, "--viewport", "640x360", "--steps", "1", "--tail-frames", "0", "--distance", "1", "--delay", "0", "--asset-wait", "0", "--frames-per-sheet", "0", "--no-overview"]);
      assert.equal(JSON.parse(readFileSync(join(cliUrlCapture, "manifest.json"), "utf8")).url, `${origin}/hidden`);
      await runCli(daemon, ["--session", "capture", "set", "viewport", "620", "340", "1.5"]);
      assert.equal((await command(daemon, "capture", "get", { kind: "viewport" })).value.scale, 1.5);
      await mcpCapture(daemon, output);

      const controller = new AbortController();
      const cancelled = command(daemon, "capture", "website-scroll-snapshot", { path: join(output, "cancelled.png"), sync_viewport: false, steps: 100, tail_frames: 0, distance: 10, delay_ms: 500, asset_wait_ms: 0, frames_per_sheet: 4, overview: false }, 200, controller.signal).catch(error => error);
      setTimeout(() => controller.abort(), 150);
      assert((await cancelled) instanceof Error);
      const deadline = Date.now() + 15_000; let recovered = false;
      while (Date.now() < deadline) { try { recovered = (await command(daemon, "capture", "eval", { expression: "42" })).value === 42; if (recovered) break; } catch {} await new Promise(resolve => setTimeout(resolve, 100)); }
      assert(recovered, "capture cancellation did not recover");
    }

    const sessions = await request(daemon, "GET", "/sessions");
    const session = sessions.sessions.find(value => value.id === "capture");
    assert(session && session.diagnostics.tcpListeners === 0 && session.diagnostics.capsuleTcpListeners === 0, JSON.stringify(session));
    for (const pid of descendants(daemon.child.pid)) browserPids.add(pid);
    const commands = [...browserPids].map(pid => { try { return readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " "); } catch { return ""; } }).join("\n").toLowerCase();
    for (const forbidden of ["node", "playwright", "juggler", "geckodriver", "marionette"]) assert(!commands.includes(forbidden), `forbidden ${forbidden} descendant`);
    assertPrivateFiles(output);
    await request(daemon, "DELETE", "/sessions");
  } finally {
    await stopDaemon(daemon);
  }
}

try {
  await runMode("native-headless", true);
  const modes = ["native-headless"];
  if (process.env.AGENTFOX_SMOKE_HEADLESS_ONLY !== "1") {
    await runMode("capsule", false);
    modes.push("capsule");
  }
  assert.deepEqual(cgroups(), baselineCgroups, `cgroup leak: ${JSON.stringify(cgroups())}`);
  console.log(JSON.stringify({ backend: "native-bidi-v2", capture: { packed: true, frameAware: true, jpeg: true, boundedBytes: true, temporaryCookieBannerMask: true }, pdf: { top: true, crossOriginFrame: true }, emulation: { viewportAndDpr: true, geolocation: true, headers: true, offline: true, explicitUnsupported: ["media", "device"] }, modes, mcp: true, cli: true, cancellationRecovery: true, tcpListeners: 0 }));
} finally {
  for (const child of daemons) child.kill("SIGKILL");
  for (const root of roots) rmSync(root, { recursive: true, force: true });
  await Promise.all([new Promise(resolve => fixture.close(resolve)), new Promise(resolve => crossFixture.close(resolve))]);
}
