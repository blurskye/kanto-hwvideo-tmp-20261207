import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const browser = process.argv[2];
if (!browser) throw new Error("usage: node notification-events-smoke.mjs /path/to/agentfox-engine/agentfox");

const fixture = createServer((request, response) => {
  if (request.url?.startsWith("/sw.js")) {
    response.writeHead(200, { "content-type": "text/javascript", "service-worker-allowed": "/" });
    response.end("self.addEventListener('install',()=>self.skipWaiting());self.addEventListener('activate',event=>event.waitUntil(clients.claim()));self.addEventListener('message',event=>event.waitUntil(new Promise(resolve=>setTimeout(resolve,250)).then(()=>registration.showNotification('worker-title',{body:'worker-body',tag:'worker-tag'}))))");
    return;
  }
  response.writeHead(200, { "content-type": "text/html" });
  response.end("<!doctype html><title>AgentFox notifications</title>");
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${fixture.address().port}`;
const profile = await mkdtemp(join(tmpdir(), "agentfox-notifications-"));
await writeFile(join(profile, "user.js"), [
  'user_pref("browser.shell.checkDefaultBrowser", false);',
  'user_pref("browser.startup.page", 0);',
  'user_pref("alerts.useSystemBackend", false);',
].join("\n"));

const child = spawn(browser, ["--no-remote", "--headless", "--profile", profile, "--webdriver-bidi-pipe", "about:blank"], {
  env: { ...process.env, MOZ_CRASHREPORTER_DISABLE: "1" },
  stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
});
let stderr = "", bytes = Buffer.alloc(0), nextId = 0;
const replies = new Map(), events = [], eventWaiters = [];
child.stderr.setEncoding("utf8");
child.stderr.on("data", chunk => stderr += chunk);
child.stdio[3].on("error", error => stderr += `\ncommand pipe: ${error}`);
child.stdio[4].on("error", error => stderr += `\nevent pipe: ${error}`);
child.stdio[4].on("data", chunk => {
  bytes = Buffer.concat([bytes, chunk]);
  for (;;) {
    const end = bytes.indexOf(0);
    if (end < 0) return;
    const packet = JSON.parse(bytes.subarray(0, end).toString("utf8"));
    bytes = bytes.subarray(end + 1);
    if (packet.id !== undefined && replies.has(packet.id)) {
      const reply = replies.get(packet.id); replies.delete(packet.id); reply(packet);
    } else if (packet.method) {
      events.push(packet);
      for (const waiter of [...eventWaiters]) waiter();
    }
  }
});
function call(method, params = {}) {
  const id = ++nextId;
  child.stdio[3].write(`${JSON.stringify({ id, method, params })}\0`);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { replies.delete(id); reject(new Error(`timeout ${method}\n${stderr}`)); }, 20_000);
    replies.set(id, packet => {
      clearTimeout(timer);
      packet.type === "error" ? reject(new Error(JSON.stringify(packet))) : resolve(packet.result);
    });
  });
}
async function waitEvent(predicate, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const index = events.findIndex(predicate);
    if (index >= 0) return events.splice(index, 1)[0];
    const remaining = deadline - Date.now();
    if (remaining <= 0) throw new Error(`notification event timeout: ${JSON.stringify(events)}\n${stderr}`);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => { eventWaiters.splice(eventWaiters.indexOf(wake), 1); reject(new Error("tick")); }, Math.min(remaining, 250));
      const wake = () => { clearTimeout(timer); eventWaiters.splice(eventWaiters.indexOf(wake), 1); resolve(); };
      eventWaiters.push(wake);
    }).catch(() => {});
  }
}

try {
  await call("session.new", { capabilities: { alwaysMatch: {} } });
  const context = (await call("browsingContext.getTree")).contexts[0].context;
  await call("agentfox:browser.notificationEventsStart");
  await call("session.subscribe", { events: ["agentfox:browser.notification"] });
  await call("permissions.setPermission", { descriptor: { name: "notifications" }, state: "granted", origin });
  await call("browsingContext.navigate", { context, url: origin, wait: "complete" });
  const pageCreated = await call("script.evaluate", {
    expression: "new Promise(resolve=>{window.agentfoxNotification=new Notification('page-title',{body:'page-body',tag:'page-tag'});agentfoxNotification.onshow=()=>resolve({permission:Notification.permission,event:'show'});agentfoxNotification.onerror=()=>resolve({permission:Notification.permission,event:'error'});setTimeout(()=>resolve({permission:Notification.permission,event:'timeout'}),1000)})",
    target: { context }, awaitPromise: true, resultOwnership: "none",
  });
  if (pageCreated.type !== "success") throw new Error(`notification creation failed: ${JSON.stringify(pageCreated)}`);
  const page = await waitEvent(event => event.method === "agentfox:browser.notification" && event.params.title === "page-title");
  if (page.params.origin !== origin || page.params.body !== "page-body" || !["requested", "shown"].includes(page.params.action)) throw new Error(`bad page notification: ${JSON.stringify(page)}`);
  await call("script.evaluate", {
    expression: "agentfoxNotification.close();true",
    target: { context }, awaitPromise: true, resultOwnership: "none",
  });
  const pageClosed = await waitEvent(event => event.method === "agentfox:browser.notification" && event.params.title === "page-title" && ["closed", "finished"].includes(event.params.action));

  await call("script.evaluate", {
    expression: "(async()=>{const registration=await navigator.serviceWorker.register('/sw.js?'+Date.now(),{updateViaCache:'none'});await navigator.serviceWorker.ready;registration.active.postMessage('show');return true})()",
    target: { context }, awaitPromise: true, resultOwnership: "none",
  });
  await call("browsingContext.navigate", { context, url: "about:blank", wait: "complete" });
  const worker = await waitEvent(event => event.method === "agentfox:browser.notification" && event.params.title === "worker-title");
  if (worker.params.origin !== origin || worker.params.body !== "worker-body" || !["requested", "shown"].includes(worker.params.action)) throw new Error(`bad worker notification: ${JSON.stringify(worker)}`);
  console.log(JSON.stringify({ pageNotification: true, serviceWorkerNotification: true, closeLifecycle: true, origin, actions: [page.params.action, pageClosed.params.action, worker.params.action] }));
  await call("browser.close");
} finally {
  fixture.close();
  if (child.exitCode === null) child.kill("SIGTERM");
  await Promise.race([new Promise(resolve => child.once("exit", resolve)), new Promise(resolve => setTimeout(resolve, 3000))]);
  await rm(profile, { recursive: true, force: true });
}
