#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2] ?? process.env.AGENTFOX_ENGINE_BROWSER;
const agent = process.env.AGENTFOX_BIN ?? new URL("../target/debug/agentfox", import.meta.url).pathname;
assert(browser, "usage: tests/profile-smoke.mjs /path/to/agentfox-engine/agentfox");
assert(existsSync(browser), `browser does not exist: ${browser}`);
assert(existsSync(agent), `agent does not exist: ${agent}`);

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

const root = mkdtempSync(join(tmpdir(), "agentfox-profile-smoke-"));
chmodSync(root, 0o700);
const profileA = join(root, "profiles", "account-a");
const profileB = join(root, "profiles", "account-b");
let server;
const children = new Set();

function runRaw(arguments_, timeout = 90_000) {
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
    }, timeout);
    child.on("error", reject);
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      children.delete(child);
      resolve({ code, signal, stderr, stdout });
    });
  });
}

async function probe(profile, url) {
  const arguments_ = ["bidi-probe", browser, "--profile", profile];
  if (url) arguments_.push("--url", url);
  const result = await runRaw(arguments_);
  assert.equal(result.code, 0, result.stderr);
  const report = JSON.parse(result.stdout);
  assert.equal(report.pipe, true);
  assert.equal(report.identity.webdriver, false);
  assert.equal(report.profile.persistent, true);
  assert.equal(report.profile.path, profile);
  assert.equal(report.tcpListeners, 0);
  return report;
}

function spawnHolder(profile, milliseconds) {
  const child = spawn(
    agent,
    ["bidi-probe", browser, "--profile", profile, "--hold-ms", String(milliseconds)],
    { env: environment, stdio: ["ignore", "pipe", "pipe"] }
  );
  children.add(child);
  child.stdoutText = "";
  child.stderrText = "";
  child.stdout.on("data", chunk => (child.stdoutText += chunk));
  child.stderr.on("data", chunk => (child.stderrText += chunk));
  child.once("close", () => children.delete(child));
  return child;
}

function waitForExit(child, timeout = 30_000) {
  return new Promise((resolve, reject) => {
    if (child.exitCode !== null || child.signalCode !== null) {
      resolve({ code: child.exitCode, signal: child.signalCode });
      return;
    }
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`holder did not exit\n${child.stderrText}`));
    }, timeout);
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal });
    });
  });
}

async function waitUntil(check, message, timeout = 15_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (await check()) return;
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

try {
  server = createServer((request, response) => {
    response.writeHead(200, {
      "Cache-Control": "no-store",
      "Content-Type": "text/html; charset=utf-8",
    });
    response.end("<!doctype html><title>AgentFox profile fixture</title>");
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  const url = `http://127.0.0.1:${port}/profile`;

  const ephemeralResult = await runRaw(["bidi-probe", browser]);
  assert.equal(ephemeralResult.code, 0, ephemeralResult.stderr);
  const ephemeral = JSON.parse(ephemeralResult.stdout);
  assert.equal(ephemeral.profile.persistent, false);
  assert.equal(ephemeral.tcpListeners, 0);
  assert.equal(existsSync(ephemeral.profile.path), false);

  const first = await probe(profileA, url);
  assert.deepEqual(first.profileState.previous, 0);
  assert.deepEqual(first.profileState.current, 1);
  assert.match(first.profileState.cookie, /agentfox_profile_probe=1/);

  const second = await probe(profileA, url);
  assert.deepEqual(second.profileState.previous, 1);
  assert.deepEqual(second.profileState.current, 2);
  assert.match(second.profileState.cookie, /agentfox_profile_probe=2/);

  const isolated = await probe(profileB, url);
  assert.deepEqual(isolated.profileState.previous, 0);
  assert.deepEqual(isolated.profileState.current, 1);

  assert.equal(statSync(join(root, "profiles")).mode & 0o777, 0o700);
  assert.equal(statSync(profileA).mode & 0o777, 0o700);
  assert.equal(statSync(join(profileA, ".agentfox.lock")).mode & 0o777, 0o600);
  assert.equal(statSync(profileA).uid, process.getuid());
  assert.equal(statSync(join(profileA, ".agentfox.lock")).uid, process.getuid());

  const linked = join(root, "linked-profile");
  symlinkSync(profileA, linked);
  const symlinkResult = await runRaw(["bidi-probe", browser, "--profile", linked]);
  assert.notEqual(symlinkResult.code, 0);
  assert.match(symlinkResult.stderr, /must not be a symlink/);
  assert(lstatSync(linked).isSymbolicLink());

  const permissive = join(root, "permissive-profile");
  mkdirSync(permissive, { mode: 0o700 });
  chmodSync(permissive, 0o755);
  const permissiveResult = await runRaw([
    "bidi-probe",
    browser,
    "--profile",
    permissive,
  ]);
  assert.notEqual(permissiveResult.code, 0);
  assert.match(permissiveResult.stderr, /expected 700/);

  const cleanHolder = spawnHolder(profileA, 2500);
  await waitUntil(
    () => descendants(cleanHolder.pid).size > 0,
    "clean holder did not launch Firefox"
  );
  const contested = await runRaw(["bidi-probe", browser, "--profile", profileA]);
  assert.notEqual(contested.code, 0);
  assert.match(contested.stderr, /profile in use/);
  const concurrentOther = await probe(profileB);
  assert.equal(concurrentOther.tcpListeners, 0);
  const cleanExit = await waitForExit(cleanHolder);
  assert.equal(cleanExit.code, 0, cleanHolder.stderrText);
  assert.equal(JSON.parse(cleanHolder.stdoutText).tcpListeners, 0);
  const afterClean = await probe(profileA, url);
  assert.equal(afterClean.profileState.previous, 2);

  const killedHolder = spawnHolder(profileA, 600_000);
  await waitUntil(
    () => descendants(killedHolder.pid).size > 0,
    "forced-termination holder did not launch Firefox"
  );
  const oldBrowserTree = descendants(killedHolder.pid);
  const killedContender = await runRaw([
    "bidi-probe",
    browser,
    "--profile",
    profileA,
  ]);
  assert.notEqual(killedContender.code, 0);
  assert.match(killedContender.stderr, /profile in use/);
  killedHolder.kill("SIGKILL");
  const killedExit = await waitForExit(killedHolder);
  assert.equal(killedExit.signal, "SIGKILL");
  await waitUntil(
    () => [...oldBrowserTree].every(pid => !alive(pid)),
    `Firefox process tree survived broker death: ${[...oldBrowserTree].filter(alive)}`
  );
  const afterKill = await probe(profileA, url);
  assert.equal(afterKill.profileState.previous, 3);

  console.log(
    JSON.stringify({
      concurrency: { differentProfiles: true, sameProfileRejected: true },
      forcedBrokerTermination: true,
      isolation: true,
      lockMode: "0600",
      persistence: { cookie: true, localStorage: true },
      profileMode: "0700",
      tcpListeners: 0,
    })
  );
} finally {
  for (const child of children) child.kill("SIGKILL");
  if (server) await new Promise(resolve => server.close(resolve));
  rmSync(root, { force: true, recursive: true });
}
