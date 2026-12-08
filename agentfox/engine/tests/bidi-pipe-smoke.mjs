import { execFile as execFileCallback, spawn } from "node:child_process";
import {createHash} from "node:crypto";
import { createServer } from "node:http";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const execFile = promisify(execFileCallback);
const browser = process.argv[2];
if (!browser) {
  throw new Error("usage: node bidi-pipe-smoke.mjs /path/to/agentfox-engine/agentfox");
}

const fixture = createServer((request,response)=>{if(request.url==="/shared.js"){response.writeHead(200,{"content-type":"text/javascript"});response.end("console.log('engine-shared-secret');onconnect=e=>e.ports[0].postMessage('ready')");return}if(request.url?.startsWith("/sw.js")){response.writeHead(200,{"content-type":"text/javascript","service-worker-allowed":"/"});response.end("console.log('engine-service-secret');self.addEventListener('install',()=>self.skipWaiting())");return}response.writeHead(200,{"content-type":"text/html"});response.end("<!doctype html><title>workers</title>")});
fixture.on("upgrade",(request,socket)=>{const accept=createHash("sha1").update(request.headers["sec-websocket-key"]+"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);socket.once("data",()=>{const payload=Buffer.from("engine-websocket-secret");socket.write(Buffer.concat([Buffer.from([0x81,payload.length]),payload]));setTimeout(()=>socket.end(Buffer.from([0x88,0])),20)})});
await new Promise((resolve,reject)=>{fixture.once("error",reject);fixture.listen(0,"127.0.0.1",resolve)});
const fixtureURL=`http://127.0.0.1:${fixture.address().port}`;

const profile = await mkdtemp(join(tmpdir(), "agentfox-bidi-"));
await writeFile(
  join(profile, "user.js"),
  'user_pref("browser.shell.checkDefaultBrowser", false);\n' +
    'user_pref("browser.startup.page", 0);\n'
);

const child = spawn(
  browser,
  [
    "--no-remote",
    "--headless",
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
child.stderr.on("data", chunk => {
  stderr += chunk;
});

let nextId = 0;
let pending = Buffer.alloc(0);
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
    const waiter = waiters.get(packet.id);
    if (waiter) {
      waiters.delete(packet.id);
      waiter(packet);
    }
  }
});

function call(method, params = {}) {
  const id = ++nextId;
  child.stdio[3].write(`${JSON.stringify({ id, method, params })}\0`);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      waiters.delete(id);
      reject(new Error(`timeout waiting for ${method}\n${stderr}`));
    }, 20_000);
    waiters.set(id, packet => {
      clearTimeout(timer);
      if (packet.type === "error") {
        reject(new Error(JSON.stringify(packet)));
      } else {
        resolve(packet.result);
      }
    });
  });
}

function uaPart(remote,inUA=false){if(!remote||typeof remote!=="object")return null;const value=remote.value??remote,result=value?.agentfoxUAWidget?true:inUA;if(result&&value?.localName&&remote.sharedId)return remote;for(const child of value?.children??[]){const found=uaPart(child,result);if(found)return found}return uaPart(value?.shadowRoot,result)}

function remoteObject(value) {
  return Object.fromEntries(value.result.value.map(([key, item]) => [key, item.value]));
}

try {
  const status = await call("session.status");
  if (!status.ready) {
    throw new Error(`BiDi is not ready: ${JSON.stringify(status)}`);
  }

  const session = await call("session.new", { capabilities: { alwaysMatch: {} } });
  if (session.capabilities.browserName !== "agentfox") {
    throw new Error(`unexpected engine identity: ${JSON.stringify(session.capabilities)}`);
  }
  const tree = await call("browsingContext.getTree");
  const context = tree.contexts[0]?.context;
  if (!context) {
    throw new Error(`no browsing context: ${JSON.stringify(tree)}`);
  }

  const userAgent = await call("script.evaluate", {
    expression: "navigator.userAgent",
    target: { context },
    awaitPromise: false,
  });
  if (!/\bFirefox\//.test(userAgent.result?.value) || /\bAgentFox\//.test(userAgent.result?.value)) {
    throw new Error(`unexpected compatibility user agent: ${JSON.stringify(userAgent)}`);
  }

  await call("browsingContext.navigate", {
    context,
    url: "data:text/html,<div id=host></div><input type=date><script>document.getElementById('host').attachShadow({mode:'closed'}).innerHTML='<button id=closed>closed</button>'</script>",
    wait: "complete",
  });
  const serializeDom = includeAgentFoxUAShadowTree =>
    call("script.evaluate", {
      expression: "document.documentElement",
      target: { context },
      awaitPromise: false,
      resultOwnership: "none",
      serializationOptions: {
        maxObjectDepth: 1,
        maxDomDepth: 20,
        includeShadowTree: "all",
        includeAgentFoxUAShadowTree,
      },
    });
  const standardDom = await serializeDom(false);
  const agentFoxDom = await serializeDom(true);
  if (JSON.stringify(standardDom).includes("agentfoxUAWidget")) {
    throw new Error("UA widget roots leaked into standard BiDi serialization");
  }
  const serialized = JSON.stringify(agentFoxDom);
  if (!serialized.includes("agentfoxUAWidget") || !serialized.includes("agentfoxEventListeners") || !serialized.includes("agentfoxAccessibility") || !serialized.includes("closed")) {
    throw new Error(`deep DOM serialization failed: ${serialized}`);
  }
  const nativePart=uaPart(agentFoxDom.result);if(!nativePart?.sharedId)throw new Error("UA widget part has no handle");const nativeDescription=await call("agentfox:dom.describe",{context,sharedId:nativePart.sharedId});if(!(nativeDescription.x>=0&&nativeDescription.y>=0))throw new Error(`UA widget geometry failed: ${JSON.stringify(nativeDescription)}`);const nativeValue=await call("agentfox:dom.access",{context,sharedId:nativePart.sharedId,action:"get",params:{property:"text"}});if(!("value" in nativeValue))throw new Error("UA widget access failed");const resolvedNative=await call("agentfox:dom.resolve",{context,sharedId:nativePart.sharedId,relation:"parent"});if(resolvedNative.type!=="node")throw new Error(`UA widget query failed: ${JSON.stringify(resolvedNative)}`);

  const webSocketStarted=await call("agentfox:browser.webSocketHistoryStart",{context,maxEntries:32,maxPayloadBytes:1024});
  if(!webSocketStarted.recording){throw new Error("WebSocket history did not start")}
  const webSocketHistory=await call("agentfox:browser.webSocketHistory",{context});
  if(!webSocketHistory.recording||webSocketHistory.bounds.maxPayloadBytes!==1024){throw new Error("WebSocket history bounds failed")}

  const workerSubscription=await call("session.subscribe",{events:["agentfox:browser.workerLogEntryAdded"],contexts:[context]});
  await call("agentfox:browser.workerConsoleStart",{contexts:[context],maxEntries:32});
  await call("browsingContext.navigate",{context,url:fixtureURL,wait:"complete"});
  await call("script.evaluate",{expression:"new Promise((resolve,reject)=>{const socket=new WebSocket(location.origin.replace('http','ws')+'/socket');socket.onopen=()=>socket.send('go');socket.onmessage=event=>{socket.close();resolve(event.data)};socket.onerror=reject})",target:{context},awaitPromise:true,resultOwnership:"none"});
  let capturedWebSocket;for(let index=0;index<40;index++){capturedWebSocket=await call("agentfox:browser.webSocketHistory",{context});if(JSON.stringify(capturedWebSocket).includes("engine-websocket-secret"))break;await new Promise(resolve=>setTimeout(resolve,25));}if(!JSON.stringify(capturedWebSocket).includes("engine-websocket-secret")){throw new Error(`WebSocket frames were not retained across navigation: ${JSON.stringify(capturedWebSocket)}`)}await call("agentfox:browser.webSocketHistoryStop",{context});
  await call("script.evaluate",{expression:"(async()=>{await new Promise((resolve,reject)=>{const w=new SharedWorker('/shared.js');w.port.onmessage=resolve;w.onerror=reject;w.port.start()});await navigator.serviceWorker.register('/sw.js?test='+Date.now(),{updateViaCache:'none'});await navigator.serviceWorker.ready;return true})()",target:{context},awaitPromise:true,resultOwnership:"none"});
  let workerHistory;
  for(let index=0;index<40;index++){workerHistory=await call("agentfox:browser.workerConsoleHistory",{context});const text=JSON.stringify(workerHistory);if(text.includes("engine-shared-secret")&&text.includes("engine-service-secret"))break;await new Promise(resolve=>setTimeout(resolve,50));}
  if(!JSON.stringify(workerHistory).includes("engine-shared-secret")||!JSON.stringify(workerHistory).includes("engine-service-secret")){throw new Error(`worker console history failed: ${JSON.stringify(workerHistory)}`)}
  await call("agentfox:browser.workerConsoleStop",{contexts:[context]});
  await call("session.unsubscribe",{subscriptions:[workerSubscription.subscription]});

  const evaluated = await call("script.evaluate", {
    expression:
      "({webdriver: navigator.webdriver, ua: navigator.userAgent, platform: navigator.platform})",
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
  const identity = remoteObject(evaluated);
  // The engine reports its own system, as stock Firefox does (dom/base/Navigator.cpp):
  // no patch overrides it, so the page sees the same system the network and fonts show.
  const platform = { win32: "Win32", darwin: "MacIntel" }[process.platform] ?? "Linux x86_64";
  if (identity.webdriver !== false || identity.platform !== platform) {
    throw new Error(`unexpected identity: ${JSON.stringify(identity)}`);
  }

  const clipboardWrite = await call("agentfox:browser.clipboardWrite", {
    value: "agentfox-clipboard",
  });
  const clipboardHidden = await call("agentfox:browser.clipboardRead", {
    includeSensitive: false,
  });
  const clipboardRead = await call("agentfox:browser.clipboardRead", {
    includeSensitive: true,
  });
  if (
    clipboardWrite.bytes !== 18 ||
    clipboardHidden.value !== null ||
    clipboardRead.value !== "agentfox-clipboard"
  ) {
    throw new Error("bounded clipboard access failed");
  }
  await call("permissions.setPermission", {
    descriptor: { name: "geolocation" },
    origin: "https://example.test",
    state: "granted",
  });
  const permissions = await call("agentfox:browser.permissions", {
    origin: "https://example.test",
  });
  if (!permissions.permissions.some(permission => permission.type === "geo")) {
    throw new Error(`permission inventory failed: ${JSON.stringify(permissions)}`);
  }
  await call("agentfox:browser.permissionsReset", {
    origin: "https://example.test",
  });
  await call("agentfox:browser.clearData", {
    origin: "https://example.test",
    types: ["cookies", "storage"],
  });
  const downloads = await call("agentfox:browser.downloads", {
    includeSensitive: false,
  });
  if (!Array.isArray(downloads.downloads) || downloads.downloads.length > 512) {
    throw new Error(`download inventory failed: ${JSON.stringify(downloads)}`);
  }

  const called = await call("script.callFunction", {
    functionDeclaration: "(left, right) => left + right",
    arguments: [
      { type: "number", value: 20 },
      { type: "number", value: 22 },
    ],
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
  if (called.type !== "success" || called.result.value !== 42) {
    throw new Error(`function call failed: ${JSON.stringify(called)}`);
  }

  const promised = await call("script.evaluate", {
    expression: "Promise.resolve(42)",
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
  if (promised.type !== "success" || promised.result.value !== 42) {
    throw new Error(`Promise bridge failed: ${JSON.stringify(promised)}`);
  }

  const thrown = await call("script.evaluate", {
    expression: '(() => { throw new Error("expected"); })()',
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  });
  if (thrown.type !== "exception" || !thrown.exceptionDetails) {
    throw new Error(`exception serialization failed: ${JSON.stringify(thrown)}`);
  }

  const { stdout: listeners } = await execFile("lsof", [
    "-nP",
    "-a",
    "-p",
    String(child.pid),
    "-iTCP",
    "-sTCP:LISTEN",
  ]).catch(error => ({ stdout: error.stdout ?? "" }));
  if (listeners.trim()) {
    throw new Error(`browser opened a TCP listener:\n${listeners}`);
  }

  console.log(
    JSON.stringify({
      context,
      identity,
      nativeRuntime: {
        uaShadowTree: true,
        clipboard: clipboardRead.bytes,
        permissions: true,
        clearData: true,
        downloads: true,
        workerConsole: true,
        webSocketHistory: true,
        callFunction: called.result.value,
        promise: promised.result.value,
        exception: thrown.type,
      },
      pipe: true,
      tcpListeners: 0,
    })
  );
  await call("browser.close");
} finally {
  child.stdio[3].end();
  await Promise.race([
    new Promise(resolve => child.once("exit", resolve)),
    new Promise(resolve => setTimeout(resolve, 5_000)),
  ]);
  if (child.exitCode === null) {
    child.kill("SIGKILL");
  }
  await rm(profile, { recursive: true, force: true });
  await new Promise(resolve=>fixture.close(resolve));
}
