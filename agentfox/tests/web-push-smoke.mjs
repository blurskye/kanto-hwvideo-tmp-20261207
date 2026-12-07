import assert from "node:assert/strict";
import { execFile as execFileCallback, spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const agent = process.env.AGENTFOX_BIN || join(process.cwd(), "target/debug/agentfox");
const engine = process.argv[2];
if (!engine) throw new Error("usage: node tests/web-push-smoke.mjs /path/to/agentfox-engine");

const fixture = createServer((request, response) => {
  if (request.url === "/sw.js") {
    response.writeHead(200, { "content-type": "application/javascript", "service-worker-allowed": "/" });
    response.end("self.addEventListener('install',()=>self.skipWaiting());self.addEventListener('activate',event=>event.waitUntil(clients.claim()))");
    return;
  }
  response.writeHead(200, { "content-type": "text/html" });
  response.end("<!doctype html><title>AgentFox Web Push</title><main>Web Push smoke</main>");
});
await new Promise((resolve, reject) => {
  fixture.once("error", reject);
  fixture.listen(0, "127.0.0.1", resolve);
});
const origin = `http://127.0.0.1:${fixture.address().port}`;
const reserve = createServer();
await new Promise((resolve, reject) => {
  reserve.once("error", reject);
  reserve.listen(0, "127.0.0.1", resolve);
});
const port = reserve.address().port;
await new Promise(resolve => reserve.close(resolve));
const state = mkdtempSync(join(tmpdir(), "agentfox-web-push-"));
const profile = join(state, "restore", "push");
mkdirSync(profile, { recursive: true, mode: 0o700 });
writeFileSync(join(profile, "user.js"), 'user_pref("dom.push.connection.enabled", false);\n', { mode: 0o600 });
const env = {
  ...process.env,
  AGENTFOX_BACKEND: "native-bidi-v2",
  AGENTFOX_BUILD_ID: "web-push-smoke",
  AGENTFOX_ENGINE_BROWSER: engine,
  AGENTFOX_HOST: "127.0.0.1",
  AGENTFOX_PORT: String(port),
  AGENTFOX_STATE_DIR: state,
};
const daemon = spawn(agent, ["daemon"], { env, stdio: ["ignore", "ignore", "pipe"] });
let daemonError = "";
daemon.stderr.setEncoding("utf8");
daemon.stderr.on("data", chunk => daemonError += chunk);
const base = `http://127.0.0.1:${port}`;
try {
  for (let attempt = 0; attempt < 150; attempt++) {
    try {
      if ((await fetch(`${base}/health`)).ok) break;
    } catch {}
    if (attempt === 149) throw new Error(`daemon did not start: ${daemonError}`);
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  async function command(args) {
    const { stdout } = await execFile(agent, args, { env, encoding: "utf8", timeout: 90_000 });
    return JSON.parse(stdout);
  }
  await command(["--session", "push", "--account", "push", "--web-push", "--json", "open", origin]);
  await command(["--session", "push", "--json", "permissions", "set", "notifications", "granted", origin]);
  const configuredKey = process.env.WEB_PUSH_APPLICATION_SERVER_KEY || "";
  const expression = `(async()=>{const registration=await navigator.serviceWorker.register('/sw.js');await navigator.serviceWorker.ready;const encoded=${JSON.stringify(configuredKey)};let key;if(encoded){const value=atob(encoded.replaceAll('-','+').replaceAll('_','/'));key=Uint8Array.from(value,c=>c.charCodeAt(0))}else{const pair=await crypto.subtle.generateKey({name:'ECDH',namedCurve:'P-256'},true,['deriveBits']);key=new Uint8Array(await crypto.subtle.exportKey('raw',pair.publicKey))}const subscription=await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:key});const proof={endpointOrigin:new URL(subscription.endpoint).origin,keyBytes:key.length,present:!!(await registration.pushManager.getSubscription())};proof.unsubscribed=await subscription.unsubscribe();proof.remaining=!!(await registration.pushManager.getSubscription());return proof})()`;
  const result = await command(["--session", "push", "--json", "eval", expression]);
  assert.equal(result.value.present, true);
  assert.equal(result.value.keyBytes, 65);
  assert.equal(result.value.unsubscribed, true);
  assert.equal(result.value.remaining, false);
  assert.match(result.value.endpointOrigin, /^https:\/\/(updates\.)?push\.services\.mozilla\.com$/);
  console.log(JSON.stringify({ webPush: true, ...result.value }));
  await command(["--session", "push", "--json", "close"]);
} finally {
  if (daemon.exitCode === null) {
    daemon.kill("SIGTERM");
    await new Promise(resolve => daemon.once("exit", resolve));
  }
  await new Promise(resolve => fixture.close(resolve));
  rmSync(state, { recursive: true, force: true });
}
