import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";

const browser = process.argv[2];
if (!browser) throw new Error("usage: node tab-workload-stress.mjs /path/to/agentfox-engine");
const tabCount = Number(process.env.AGENTFOX_STRESS_TABS ?? 64);
const rounds = Number(process.env.AGENTFOX_STRESS_ROUNDS ?? 4);
if (!Number.isInteger(tabCount) || tabCount < 8 || tabCount > 128) throw new Error("AGENTFOX_STRESS_TABS must be 8..128");
if (!Number.isInteger(rounds) || rounds < 1 || rounds > 20) throw new Error("AGENTFOX_STRESS_ROUNDS must be 1..20");

const profile = await mkdtemp(join(tmpdir(), "agentfox-tab-stress-"));
const child = spawn(browser, ["--no-remote", "--headless", "--profile", profile, "--webdriver-bidi-pipe", "about:blank"], {
  env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" },
  stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
});
let stderr = "";
child.stderr.setEncoding("utf8");
child.stderr.on("data", chunk => (stderr += chunk));
let nextId = 0;
let pending = Buffer.alloc(0);
const waiters = new Map();
child.stdio[4].on("data", chunk => {
  pending = Buffer.concat([pending, chunk]);
  for (;;) {
    const end = pending.indexOf(0);
    if (end < 0) break;
    const packet = JSON.parse(pending.subarray(0, end).toString("utf8"));
    pending = pending.subarray(end + 1);
    const waiter = waiters.get(packet.id);
    if (waiter) {
      waiters.delete(packet.id);
      packet.type === "error" ? waiter.reject(new Error(JSON.stringify(packet))) : waiter.resolve(packet.result);
    }
  }
});
child.once("exit", code => {
  for (const waiter of waiters.values()) waiter.reject(new Error(`Firefox exited ${code}\n${stderr}`));
  waiters.clear();
});
function call(method, params = {}, timeout = 60_000) {
  const id = ++nextId;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      waiters.delete(id);
      reject(new Error(`timeout waiting for ${method}\n${stderr}`));
    }, timeout);
    waiters.set(id, {
      resolve: value => { clearTimeout(timer); resolve(value); },
      reject: error => { clearTimeout(timer); reject(error); },
    });
    child.stdio[3].write(`${JSON.stringify({ id, method, params })}\0`);
  });
}
async function batches(values, size, operation) {
  const output = [];
  for (let index = 0; index < values.length; index += size) {
    output.push(...await Promise.all(values.slice(index, index + size).map(operation)));
  }
  return output;
}
async function processTreeRss(rootPid) {
  const pids = (await readdir("/proc")).filter(value => /^\d+$/.test(value));
  const rows = await Promise.all(pids.map(async pid => {
    try {
      const [stat, status] = await Promise.all([
        readFile(`/proc/${pid}/stat`, "utf8"),
        readFile(`/proc/${pid}/status`, "utf8"),
      ]);
      const fields = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
      return { pid: Number(pid), ppid: Number(fields[1]), rss: Number(status.match(/^VmRSS:\s+(\d+)/m)?.[1] ?? 0) };
    } catch { return null; }
  }));
  const children = new Map();
  for (const row of rows.filter(Boolean)) {
    const values = children.get(row.ppid) ?? [];
    values.push(row);
    children.set(row.ppid, values);
  }
  let rss = 0;
  const pendingPids = [rootPid];
  while (pendingPids.length) {
    const pid = pendingPids.pop();
    const row = rows.find(value => value?.pid === pid);
    rss += row?.rss ?? 0;
    pendingPids.push(...(children.get(pid) ?? []).map(value => value.pid));
  }
  return rss;
}
const page = index => `data:text/html,<title>stress-${index}</title><canvas width=320 height=180></canvas><main></main><script>const c=document.querySelector('canvas').getContext('2d');for(let i=0;i<200;i++){c.fillStyle='hsl('+i+',70%25,50%25)';c.fillRect(i%40*8,Math.floor(i/40)*36,8,36);const n=document.createElement('span');n.textContent=i;document.querySelector('main').append(n)}</script>`;
const workerExpression = `new Promise((resolve,reject)=>{const source='onmessage=e=>{let n=0;for(let i=0;i<200000;i++)n=(n+i)%1000003;postMessage(n)}';const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));worker.onmessage=e=>{worker.terminate();resolve({worker:e.data,nodes:document.querySelectorAll('*').length,title:document.title})};worker.onerror=reject;worker.postMessage(1)})`;
const started = performance.now();
let contexts = [];
try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const tree = await call("browsingContext.getTree");
  contexts.push(tree.contexts[0].context);
  const created = await batches(Array.from({ length: tabCount - 1 }), 32, () => call("browsingContext.create", { type: "tab" }));
  contexts.push(...created.map(value => value.context));
  await batches(contexts, 32, (context, index) => call("browsingContext.navigate", { context, url: page(index), wait: "complete" }));

  let evaluations = 0;
  let captures = 0;
  for (let round = 0; round < rounds; round++) {
    const values = await batches(contexts, 32, context => call("script.evaluate", {
      expression: workerExpression,
      target: { context },
      awaitPromise: true,
      resultOwnership: "none",
    }));
    for (const value of values) {
      if (value.type !== "success" || value.result?.type !== "object") throw new Error(`bad evaluation: ${JSON.stringify(value)}`);
    }
    evaluations += values.length;
    const sampled = contexts.filter((_, index) => index % Math.max(1, Math.floor(contexts.length / 8)) === 0).slice(0, 8);
    const images = await batches(sampled, 8, context => call("browsingContext.captureScreenshot", { context, origin: "viewport", format: { type: "image/png" } }));
    if (images.some(value => typeof value.data !== "string" || value.data.length < 1000)) throw new Error("invalid screenshot under load");
    captures += images.length;

    if (round + 1 < rounds) {
      const churn = contexts.splice(-Math.min(16, contexts.length - 1));
      await batches(churn, 16, context => call("browsingContext.close", { context }));
      const replacements = await batches(churn, 16, () => call("browsingContext.create", { type: "tab" }));
      const replacementContexts = replacements.map(value => value.context);
      await batches(replacementContexts, 16, (context, index) => call("browsingContext.navigate", { context, url: page(round * 1000 + index), wait: "complete" }));
      contexts.push(...replacementContexts);
    }
  }
  const finalTree = await call("browsingContext.getTree");
  if (finalTree.contexts.length !== tabCount) throw new Error(`expected ${tabCount} tabs, got ${finalTree.contexts.length}`);
  const rssKiB = await processTreeRss(child.pid);
  console.log(JSON.stringify({ tabs: tabCount, rounds, evaluations, captures, churned: Math.min(16, tabCount - 1) * Math.max(0, rounds - 1), durationMs: Math.round(performance.now() - started), processTreeRssKiB: rssKiB }));
} finally {
  if (child.exitCode === null) {
    child.kill("SIGTERM");
    await new Promise(resolve => child.once("exit", resolve));
  }
  await rm(profile, { recursive: true, force: true });
}
