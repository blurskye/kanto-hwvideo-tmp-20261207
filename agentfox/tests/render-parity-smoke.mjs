#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser, "usage: tests/render-parity-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(browser), `browser does not exist: ${browser}`);
assert(existsSync(agent), `agent does not exist: ${agent}`);
assert(process.env.AGENTFOX_WESTON, "AGENTFOX_WESTON must name Weston 16 with the GL renderer");
assert(
  process.env.AGENTFOX_GL_LIBRARY_PATH,
  "AGENTFOX_GL_LIBRARY_PATH must provide libEGL, libGL, and libpci"
);

const root = mkdtempSync(join(tmpdir(), "agentfox-render-smoke-"));
chmodSync(root, 0o700);
const profile = join(root, "profile");
const environment = { ...process.env };
for (const name of [
  "AGENTFOX_CGROUP_CPU_PERCENT",
  "AGENTFOX_CGROUP_MEMORY_HIGH",
  "AGENTFOX_CGROUP_MEMORY_MAX",
  "AGENTFOX_CGROUP_PIDS_MAX",
  "AGENTFOX_CGROUP_ROOT",
  "AGENTFOX_ENGINE_RENDER_MODE",
]) {
  delete environment[name];
}
const children = new Set();
let server;

function run(arguments_, extraEnvironment = {}, timeout = 90_000) {
  return new Promise((resolve, reject) => {
    const child = spawn(agent, arguments_, {
      env: { ...environment, ...extraEnvironment },
      stdio: ["ignore", "pipe", "pipe"],
    });
    children.add(child);
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", chunk => (stdout += chunk));
    child.stderr.on("data", chunk => (stderr += chunk));
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`render command timed out: ${arguments_.join(" ")}\n${stderr}`));
    }, timeout);
    child.on("error", reject);
    child.on("close", code => {
      clearTimeout(timer);
      children.delete(child);
      if (code !== 0) {
        reject(new Error(`render command exited ${code}: ${stderr}`));
        return;
      }
      resolve(JSON.parse(stdout));
    });
  });
}

function spawnHolder(profilePath) {
  const child = spawn(
    agent,
    ["bidi-probe", browser, "--profile", profilePath, "--hold-ms", "600000"],
    {
      env: { ...environment, AGENTFOX_ENGINE_RENDER_MODE: "capsule" },
      stdio: ["ignore", "pipe", "pipe"],
    }
  );
  children.add(child);
  child.once("close", () => children.delete(child));
  return child;
}

async function waitUntil(check, message, timeout = 15_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (check()) return;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  throw new Error(message);
}

function descendants(rootPid) {
  const found = new Set();
  const pending = [rootPid];
  while (pending.length) {
    const pid = pending.pop();
    let content;
    try {
      content = readFileSync(`/proc/${pid}/task/${pid}/children`, "utf8");
    } catch {
      continue;
    }
    for (const value of content.trim().split(/\s+/)) {
      if (!value) continue;
      const child = Number(value);
      if (!found.has(child)) {
        found.add(child);
        pending.push(child);
      }
    }
  }
  return found;
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function capsuleDirs() {
  return new Set(
    readdirSync(tmpdir())
      .filter(name => name.startsWith("agentfox-wayland-"))
      .map(name => join(tmpdir(), name))
  );
}

function gpuAssertions(report) {
  assert.equal(report.capsuleTcpListeners, 0);
  assert.equal(report.tcpListeners, 0);
  assert.equal(report.firefoxGpu.accelerated, true);
  assert.equal(report.firefoxGpu.driDriver, "radeonsi");
  assert.match(report.firefoxGpu.renderer, /radeonsi.*renoir/i);
  assert.doesNotMatch(report.firefoxGpu.renderer, /llvmpipe|softpipe|swrast/i);
  assert.match(report.firefoxGpu.renderDevice, /^\/dev\/dri\/renderD/);
  assert(report.metrics.webgl, "Firefox did not create a hardware WebGL context");
  assert.equal(report.metrics.webgl.vendor, "AMD");
}

function identity(report) {
  return {
    colorDepth: report.metrics.colorDepth,
    devicePixelRatio: report.metrics.devicePixelRatio,
    innerHeight: report.metrics.innerHeight,
    innerWidth: report.metrics.innerWidth,
    media: report.metrics.media,
    outerHeight: report.metrics.outerHeight,
    outerWidth: report.metrics.outerWidth,
    pixelDepth: report.metrics.pixelDepth,
    platform: report.metrics.platform,
    screen: report.metrics.screen,
    ua: report.metrics.ua,
    webdriver: report.metrics.webdriver,
    webgl: report.metrics.webgl,
    webgpu: report.metrics.webgpu,
  };
}

try {
  server = createServer((request, response) => {
    const send = () => {
      response.writeHead(200, {
        "Cache-Control": "no-store",
        "Content-Type": "text/html; charset=utf-8",
      });
      response.end(`<!doctype html>
        <meta name="color-scheme" content="light dark">
        <style>
          :root { color-scheme: light dark; }
          * { box-sizing: border-box; }
          body { margin: 0; background: Canvas; color: CanvasText; font: 18px system-ui, sans-serif; }
          main { width: 900px; margin: 32px auto; padding: 28px; border: 2px solid #d65a31; }
          h1 { margin: 0 0 18px; font: 700 42px Georgia, serif; letter-spacing: -1px; }
          .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 18px; }
          .panel { min-height: 180px; padding: 18px; border: 1px solid GrayText; }
          button, input { font: inherit; margin: 8px; padding: 8px 12px; }
        </style>
        <main>
          <h1>AgentFox Render 152</h1>
          <div class="grid">
            <section class="panel"><button>Native control</button><input value="Renoir"></section>
            <canvas class="panel" id="canvas" width="400" height="180"></canvas>
          </div>
        </main>
        <script>
          const context = canvas.getContext('2d');
          context.fillStyle = '#17324d'; context.fillRect(0, 0, 400, 180);
          context.fillStyle = '#f5c45e'; context.font = '26px sans-serif';
          context.fillText('GPU • PIPE • 152', 26, 98);
        </script>`);
    };
    if (request.url.startsWith("/slow")) setTimeout(send, 750);
    else send();
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  const url = `http://127.0.0.1:${port}/render`;
  const baseline = join(root, "headed-control.png");
  const reports = { "native-headless": [], headed: [], capsule: [] };

  for (const mode of ["headed", "native-headless", "capsule"]) {
    for (let runIndex = 0; runIndex < 3; runIndex++) {
      const output = mode === "headed" && runIndex === 0
        ? baseline
        : join(root, `${mode}-${runIndex}.png`);
      const arguments_ = [
        "bidi-render",
        browser,
        "--profile",
        profile,
        "--mode",
        mode,
        "--url",
        url,
        "--output",
        output,
      ];
      if (!(mode === "headed" && runIndex === 0)) {
        arguments_.push("--compare", baseline);
      }
      const report = await run(arguments_);
      if (mode === "headed" && runIndex === 0) {
        environment.AGENTFOX_WINDOW = `${report.metrics.outerWidth}x${report.metrics.outerHeight}+0+0`;
      }
      gpuAssertions(report);
      assert.equal(report.mode, mode);
      assert.equal(report.screenshot.saved, true);
      assert.equal(statSync(output).mode & 0o777, 0o600);
      reports[mode].push(report);
    }
  }

  for (const mode of Object.keys(reports)) {
    assert.equal(new Set(reports[mode].map(report => report.screenshot.pixelSha1)).size, 1);
    assert.equal(new Set(reports[mode].map(report => report.screenshot.pngSha1)).size, 1);
  }
  const control = reports.headed[0];
  for (const capsule of reports.capsule) {
    assert.deepEqual(identity(capsule), identity(control));
    assert.equal(capsule.screenshot.comparison.differentPixels, 0);
    assert.equal(capsule.screenshot.comparison.ratio, 0);
    assert.equal(capsule.capsule.hardware, true);
    assert.equal(capsule.capsule.usingGL, true);
    assert.equal(capsule.windowCalibration.matched, true);
    assert.deepEqual(
      { width: capsule.metrics.outerWidth, height: capsule.metrics.outerHeight },
      { width: control.metrics.outerWidth, height: control.metrics.outerHeight }
    );
    assert.match(capsule.capsule.glRenderer, /radeonsi.*renoir/i);
    assert.doesNotMatch(capsule.capsule.glRenderer, /llvmpipe|softpipe|swrast|pixman/i);
  }
  const nativeHeadless = reports["native-headless"][0];
  assert.notDeepEqual(identity(nativeHeadless), identity(control));
  assert(nativeHeadless.screenshot.comparison.differentPixels > 0);
  assert(nativeHeadless.screenshot.comparison.ratio > 0);

  const cgroupReport = await run(
    [
      "bidi-render",
      browser,
      "--profile",
      profile,
      "--mode",
      "capsule",
      "--url",
      url,
    ],
    {
      AGENTFOX_CGROUP_CPU_PERCENT: "200",
      AGENTFOX_CGROUP_MEMORY_HIGH: "1GiB",
      AGENTFOX_CGROUP_MEMORY_MAX: "2GiB",
      AGENTFOX_CGROUP_PIDS_MAX: "512",
    }
  );
  assert.equal(cgroupReport.resources.browserMember, true);
  assert.equal(cgroupReport.resources.capsuleMember, true);
  assert.equal(cgroupReport.resources.brokerOutside, true);
  assert.equal(existsSync(cgroupReport.resources.path), false);

  const [parallelA, parallelB] = await Promise.all([
    run([
      "bidi-render", browser, "--profile", join(root, "parallel-a"), "--mode", "capsule", "--url", `http://127.0.0.1:${port}/slow-a`,
    ]),
    run([
      "bidi-render", browser, "--profile", join(root, "parallel-b"), "--mode", "capsule", "--url", `http://127.0.0.1:${port}/slow-b`,
    ]),
  ]);
  gpuAssertions(parallelA);
  gpuAssertions(parallelB);

  const before = capsuleDirs();
  const holder = spawnHolder(join(root, "forced-stop"));
  await waitUntil(
    () => descendants(holder.pid).size > 1 && [...capsuleDirs()].some(path => !before.has(path)),
    "capsule holder did not start"
  );
  const oldTree = descendants(holder.pid);
  const createdDirs = [...capsuleDirs()].filter(path => !before.has(path));
  holder.kill("SIGKILL");
  await new Promise(resolve => holder.once("close", resolve));
  await waitUntil(
    () => [...oldTree].every(pid => !alive(pid)) && createdDirs.every(path => !existsSync(path)),
    "capsule processes or runtime directory survived broker death"
  );

  const capsuleOuter = reports.capsule[0].metrics;
  const controlOuter = control.metrics;
  console.log(
    JSON.stringify({
      capsule: {
        firefoxRenderer: reports.capsule[0].firefoxGpu.renderer,
        hardware: true,
        comparedIdentitySignalsMatch: true,
        geometryCalibrated: reports.capsule[0].windowCalibration.matched,
        geometryTarget: environment.AGENTFOX_WINDOW,
        outerSizeDelta: {
          height: capsuleOuter.outerHeight - controlOuter.outerHeight,
          width: capsuleOuter.outerWidth - controlOuter.outerWidth,
        },
        pixelDifference: reports.capsule[0].screenshot.comparison,
        pixelSha1: reports.capsule[0].screenshot.pixelSha1,
        westonRenderer: reports.capsule[0].capsule.glRenderer,
      },
      control: "headed",
      controlPixelSha1: control.screenshot.pixelSha1,
      nativeHeadless: {
        comparedIdentitySignalsMatch: false,
        media: nativeHeadless.metrics.media,
        pixelDifference: nativeHeadless.screenshot.comparison,
        pixelSha1: nativeHeadless.screenshot.pixelSha1,
        screen: nativeHeadless.metrics.screen,
      },
      runsPerMode: 3,
      selectedOperationalMode: "capsule",
      tcpListeners: 0,
    })
  );
} finally {
  for (const child of children) child.kill("SIGKILL");
  if (server) await new Promise(resolve => server.close(resolve));
  rmSync(root, { force: true, recursive: true });
}
