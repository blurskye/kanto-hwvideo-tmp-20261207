import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer as httpServer } from "node:http";
import { createServer as http2Server } from "node:http2";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createServer as tlsServer } from "node:tls";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { clientHelloReader, h2PrefaceReader } from "./network-fingerprint-wire.mjs";

const [binary, ...args] = process.argv.slice(2);
const headed = args.includes("--headed");
const stockIndex = args.indexOf("--stock");
const stock = stockIndex < 0 ? undefined : args[stockIndex + 1];
assert(binary && (stockIndex < 0 || stock && !stock.startsWith("--")) &&
  args.every((arg, i) => arg === "--headed" || i === stockIndex || i === stockIndex + 1 && stockIndex >= 0),
"usage: network-fingerprint-smoke.mjs /path/to/agentfox [--stock /path/to/firefox] [--headed]");
if (headed) assert(process.env.WAYLAND_DISPLAY, "headed comparison requires the Weston capsule");

const host = "network-fingerprint.test";
const listenHost = "127.0.0.1";
const port = server => server.address().port;
const netURL = server => `https://${host}:${port(server)}/`;
const idleMs = 30_000;
const afterLoadMs = 10_000;
// Safe Browsing starts from Firefox's startup idle tasks: 7 s to past 35 s after
// launch on the builder, in both browsers. Each run waits for it, up to this long.
const safeBrowsingMs = 90_000;
const safeBrowsingHost = /^safebrowsing\.|^sb-ssl\.google\.com$/;
const variants = [
  { label: "agentfox-ordinary", path: binary },
  { label: "agentfox-pipe", path: binary, pipe: true },
  ...(stock ? [{ label: "stock", path: stock, stock: true }] : []),
];
const exec = promisify(execFile);
const root = await mkdtemp(join(tmpdir(), "af-network-"));
const servers = [];
const sockets = new Set();
const errors = [];

function deferred() {
  const result = Promise.withResolvers();
  // Listeners may fire before the launch handshake has completed.
  result.promise.catch(() => {});
  return result;
}

function deadline(promise, ms, name) {
  let timer;
  return Promise.race([promise, new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${name} timed out after ${ms} ms`)), ms);
  })]).finally(() => clearTimeout(timer));
}

function socketTrack(socket) {
  sockets.add(socket);
  socket.once("close", () => sockets.delete(socket));
  socket.on("error", () => {});
  return socket;
}

async function listen(server) {
  servers.push(server);
  server.on("connection", socketTrack);
  server.listen(0, listenHost);
  await once(server, "listening");
  return server;
}

function connectPipe(child) {
  let buffer = "";
  let id = 0;
  const waiters = new Map();
  child.stdio[4].setEncoding("utf8");
  child.stdio[4].on("data", chunk => {
    buffer += chunk;
    let end;
    while ((end = buffer.indexOf("\0")) >= 0) {
      const reply = JSON.parse(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      const waiter = waiters.get(reply.id);
      if (!waiter) continue;
      if (reply.type === "error") waiter.reject(new Error(JSON.stringify(reply)));
      else waiter.resolve(reply.result);
    }
  });
  child.stdio[3].on("error", () => {});
  return async (method, params = {}, ms = 20_000) => {
    const command = ++id;
    const result = deferred();
    waiters.set(command, result);
    child.stdio[3].write(JSON.stringify({ id: command, method, params }) + "\0", error => {
      if (error) result.reject(error);
    });
    try {
      return await deadline(result.promise, ms, method);
    } finally {
      waiters.delete(command);
    }
  };
}

async function certificates() {
  const ca = join(root, "ca.pem");
  const caKey = join(root, "ca.key");
  const key = join(root, "leaf.key");
  const csr = join(root, "leaf.csr");
  const cert = join(root, "leaf.pem");
  const ext = join(root, "leaf.ext");
  await writeFile(ext, `basicConstraints=critical,CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:${host}\n`);
  await exec("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-noenc", "-days", "2",
    "-subj", "/CN=AgentFox local smoke CA", "-addext", "basicConstraints=critical,CA:TRUE",
    "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", caKey, "-out", ca]);
  await exec("openssl", ["req", "-new", "-newkey", "rsa:2048", "-noenc",
    "-subj", `/CN=${host}`, "-keyout", key, "-out", csr]);
  await exec("openssl", ["x509", "-req", "-in", csr, "-CA", ca, "-CAkey", caKey, "-set_serial", "1",
    "-days", "2", "-extfile", ext, "-out", cert]);
  return { ca, key: await readFile(key), cert: await readFile(cert) };
}

async function profileFor(variant, phase, extra, ca) {
  const profile = join(root, phase + "-" + variant.label);
  await mkdir(profile, { mode: 0o700 });
  const prefs = {
    "network.dns.localDomains": host,
    // The daemon's fresh profile settings, also applied to the reference
    // navigation profiles. For the background run let stock show its first-run
    // chrome and make the corresponding network attempts.
    ...(phase !== "background" || !variant.stock ? {
      "browser.shell.checkDefaultBrowser": false,
      "browser.startup.page": 0,
    } : {}),
    ...extra,
  };
  await writeFile(join(profile, "user.js"), Object.entries(prefs)
    .map(([name, value]) => `user_pref(${JSON.stringify(name)}, ${JSON.stringify(value)});\n`).join(""),
  { mode: 0o600 });
  if (ca) {
    const db = "sql:" + profile;
    await exec("certutil", ["-N", "-d", db, "--empty-password"]);
    await exec("certutil", ["-A", "-d", db, "-n", "AgentFox local smoke CA", "-t", "C,,", "-i", ca]);
  }
  return profile;
}

async function runBrowser(variant, profile, startURL, collect, recording) {
  const env = { ...process.env, TMPDIR: profile };
  delete env.AGENTFOX_WEB_PUSH;
  delete env.AGENTFOX_DEBUG_ACCESS;
  if (headed) delete env.MOZ_HEADLESS;
  if (variant.stock && env.AGENTFOX_STOCK_LIBS) {
    env.LD_LIBRARY_PATH = [env.AGENTFOX_STOCK_LIBS, env.LD_LIBRARY_PATH].filter(Boolean).join(":");
  }
  const start = performance.now();
  if (recording) recording.start = start;
  const child = spawn(resolve(variant.path), [
    "--no-remote",
    ...(headed ? ["--width", "1200", "--height", "800"] : ["--headless"]),
    "--profile", profile,
    ...(variant.pipe ? ["--webdriver-bidi-pipe", "about:blank"] : [startURL]),
  ], { env, stdio: ["ignore", "ignore", "pipe", ...(variant.pipe ? ["pipe", "pipe"] : [])] });
  let diagnostics = "";
  child.stderr.on("data", chunk => { diagnostics = (diagnostics + chunk).slice(-12000); });
  const ended = once(child, "exit");
  const earlyExit = ended.then(([code, signal]) => {
    throw new Error(`${variant.label} exited (code=${code}, signal=${signal})`);
  });
  const call = variant.pipe ? connectPipe(child) : undefined;
  let context;
  try {
    return await Promise.race([earlyExit, (async () => {
      if (call) {
        await call("session.new", { capabilities: { alwaysMatch: {} } });
        ({ context } = (await call("browsingContext.getTree")).contexts[0]);
      }
      const navigate = call && ((url, wait = "none") => call("browsingContext.navigate", { context, url, wait }));
      return collect({ navigate, start });
    })()]);
  } catch (error) {
    console.error(variant.label, diagnostics);
    throw error;
  } finally {
    if (child.pid && child.exitCode === null && child.signalCode === null) {
      if (call) await call("browser.close", {}, 2000).catch(() => {});
      child.kill("SIGTERM");
      const timer = setTimeout(() => child.kill("SIGKILL"), 4000);
      try { await ended; } finally { clearTimeout(timer); }
    }
  }
}

async function measurement(name, run) {
  try {
    const result = await run();
    console.log(name + " " + JSON.stringify(result));
    return result;
  } catch (error) {
    console.error(name, error);
    errors.push(name);
    return undefined;
  }
}

async function compare(name, run) {
  const results = [];
  for (const variant of variants) {
    results.push(await measurement(name + " " + variant.label, () => run(variant)));
  }
  for (let i = 1; i < variants.length; i++) {
    if (results[0] !== undefined && results[i] !== undefined) {
      await measurement(name + " equal " + variants[i].label, () => {
        assert.deepEqual(results[i], results[0], `${name} differs from ${variants[0].label}`);
        return true;
      });
    }
  }
}

async function captureHellos() {
  let active;
  const server = await listen(createServer(socket => {
    const capture = active;
    const read = clientHelloReader();
    socket.on("data", data => {
      try {
        const hello = read(data);
        if (!hello) return;
        assert.deepEqual(hello.extensions.find(ext => ext.type === 0)?.value, [{ type: 0, name: host }], "expected hostname SNI");
        assert(hello.extensions.find(ext => ext.type === 16)?.value.includes("h2"), "missing h2 ALPN offer");
        capture.resolve(hello);
        socket.destroy();
      } catch (error) {
        capture.reject(error);
        socket.destroy();
      }
    });
  }));
  await compare("TLS ClientHello", async variant => {
    active = deferred();
    const profile = await profileFor(variant, "client-hello", { "network.proxy.type": 0 });
    const url = netURL(server);
    return runBrowser(variant, profile, url, async ({ navigate }) => {
      // The fixture intentionally closes as soon as it has the first ClientHello.
      const capture = active;
      if (navigate) void navigate(url).catch(capture.reject);
      return deadline(capture.promise, 25_000, "ClientHello");
    });
  });
}

async function captureH2(tls) {
  let active;
  const decoder = await listen(http2Server());
  decoder.on("stream", (stream, headers, flags, rawHeaders) => {
    if (headers[":path"] === "/" && headers[":method"] === "GET") {
      const capture = captures.get(stream.session.socket.remotePort);
      try {
        assert(capture, "could not associate decoded headers with captured frames");
        assert.equal(stream.id, capture.flight.headerStream);
        const entries = Array.from({ length: rawHeaders.length / 2 }, (_, i) => rawHeaders.slice(i * 2, i * 2 + 2));
        assert.deepEqual(new Set(entries.filter(([name]) => name.startsWith(":")).map(([name]) => name)),
          new Set([":method", ":scheme", ":authority", ":path"]));
        assert(entries.some(([name]) => name === "user-agent"), "missing regular headers");
        capture.result.resolve({ ...capture.flight, headers: entries });
      } catch (error) { (capture?.result ?? active).reject(error); }
    }
    stream.respond({ ":status": 200, "content-type": "text/html", "cache-control": "no-store" });
    stream.end("<!doctype html><title>HTTP/2 fixture</title>");
  });
  const captures = new Map();
  const server = await listen(tlsServer({ ...tls, ALPNProtocols: ["h2"] }, socket => {
    const result = active;
    socketTrack(socket);
    const read = h2PrefaceReader();
    let buffered = [];
    socket.on("data", function inspect(data) {
      try {
        assert.equal(socket.alpnProtocol, "h2");
        buffered.push(data);
        const flight = read(data);
        if (!flight) return;
        socket.off("data", inspect);
        socket.pause();
        // Delay the decoder's SETTINGS until the first request header block
        // arrives, so ordering does not depend on the server's ACK race.
        const peer = socketTrack(createConnection({ host: listenHost, port: port(decoder) }, () => {
          const localPort = peer.localPort;
          captures.set(localPort, { result, flight });
          peer.once("close", () => captures.delete(localPort));
          for (const chunk of buffered) peer.write(chunk);
          buffered = [];
          socket.pipe(peer).pipe(socket);
        }));
        socket.once("close", () => peer.destroy());
      } catch (error) {
        result.reject(error);
        socket.destroy();
      }
    });
  }));
  await compare("HTTP/2", async variant => {
    active = deferred();
    const profile = await profileFor(variant, "http2", { "network.proxy.type": 0 }, tls.ca);
    const url = netURL(server);
    return runBrowser(variant, profile, url, async ({ navigate }) => {
      const capture = active;
      if (navigate) void navigate(url, "complete").catch(capture.reject);
      return deadline(capture.promise, 25_000, "trusted HTTP/2 navigation");
    });
  });
}

const classify = host => {
  if (host === "incoming.telemetry.mozilla.org" || host === "config.telemetry.mozilla.org" ||
      host === "crash-reports.mozilla.com" || host === "aus5.mozilla.org") {
    return { kind: "network-observer-only", service: "telemetry/crash/application updates; do not add pings" };
  }
  if (host === "firefox.settings.services.mozilla.com" || host === "settings.services.mozilla.com" ||
      host === "remote-settings-cdn.mozilla.net" || host === "tracking-protection.cdn.mozilla.net" ||
      host === "shavar.services.mozilla.com") {
    return { kind: "potentially page-observable", service: "Remote Settings or tracking protection rules" };
  }
  if (safeBrowsingHost.test(host)) {
    return { kind: "potentially page-observable", service: "Safe Browsing protection (official key from the stock build)" };
  }
  if (host === "location.services.mozilla.com" || host === "www.googleapis.com") {
    return { kind: "potentially page-observable", service: "region/geolocation or another API at this hostname" };
  }
  if (/^detectportal\.|^ipv[46]\.test\./.test(host)) {
    return { kind: "potentially page-observable", service: "captive portal/connectivity; can affect online state" };
  }
  return { kind: "unattributed", service: "hostname alone is not enough to classify" };
};

function geometryPage() {
  return `<!doctype html><meta charset="utf-8"><title>Work area</title><link rel="icon" href="data:,">
<script>
addEventListener("load", () => setTimeout(() => {
  const report = {
    screen: Object.fromEntries(["width","height","availWidth","availHeight","availLeft","availTop"].map(k => [k, screen[k]])),
    outerWidth, outerHeight, chromeWidth: outerWidth - innerWidth, chromeHeight: outerHeight - innerHeight,
    screenX, screenY, devicePixelRatio
  };
  void fetch("/geometry", {method: "POST", body: JSON.stringify(report)});
}, 1000));
</script>`;
}

async function background() {
  let active;
  const proxy = await listen(httpServer((request, response) => {
    const url = new URL(request.url, `http://${request.headers.host}`);
    const run = active;
    run.record(request.method, url.hostname);
    if (url.origin !== origin) {
      response.writeHead(502, { "Connection": "close" }).end();
      return;
    }
    if (url.pathname === "/" && request.method === "GET") {
      run.loaded.resolve();
      response.writeHead(200, { "Content-Type": "text/html", "Cache-Control": "no-store" }).end(geometryPage());
    } else if (url.pathname === "/geometry" && request.method === "POST") {
      request.setEncoding("utf8");
      let body = "";
      request.on("data", chunk => {
        body += chunk;
        if (body.length > 4096) request.destroy();
      });
      request.on("end", () => {
        try { run.geometry.resolve(JSON.parse(body)); }
        catch (error) { run.geometry.reject(error); }
        response.writeHead(204).end();
      });
    } else {
      response.writeHead(404).end();
    }
  }));
  // .localhost is exempt from HTTPS-First. Force the fixture through the
  // same proxy as other requests rather than bypassing it as loopback.
  const origin = "http://network-fingerprint.localhost";
  const fixtureHost = new URL(origin).hostname;
  proxy.on("connect", (request, socket) => {
    active.record("CONNECT", new URL("https://" + request.url).hostname);
    socket.end("HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
  });
  const prefs = {
    "network.proxy.type": 1,
    "network.proxy.http": listenHost,
    "network.proxy.http_port": port(proxy),
    "network.proxy.ssl": listenHost,
    "network.proxy.ssl_port": port(proxy),
    "network.proxy.no_proxies_on": "",
    "network.proxy.allow_hijacking_localhost": true,
    // Safe Browsing's first update waits 3 s plus a random 0-60 s (UrlClassifierListManager),
    // longer than this window allows; a past next-update time starts it at once in both.
    "browser.safebrowsing.provider.google4.nextupdatetime": "1",
    "browser.safebrowsing.provider.google.nextupdatetime": "1",
  };
  const results = {};
  for (const variant of variants.filter(v => v.pipe || v.stock)) {
    results[variant.label] = await measurement("background/work-area " + variant.label, async () => {
      const profile = await profileFor(variant, "background", prefs);
      const traffic = [];
      const run = {
        loaded: deferred(),
        geometry: deferred(),
        safeBrowsing: deferred(),
        record(method, host) {
          if (traffic.length >= 10000) throw new Error("proxy record limit exceeded");
          traffic.push({ ms: Math.round(performance.now() - run.start), method, host });
          if (safeBrowsingHost.test(host)) run.safeBrowsing.resolve();
        },
      };
      const bootstrap = join(profile, "bootstrap.html");
      await writeFile(bootstrap, `<!doctype html><title>Idle before fixture</title><script>
        setTimeout(() => location.replace(${JSON.stringify(origin + "/")}), Math.max(0, ${Date.now() + idleMs} - Date.now()));
      </script>`);
      active = run;
      return runBrowser(variant, profile, pathToFileURL(bootstrap).href, async ({ navigate, start }) => {
        if (navigate) {
          await sleep(Math.max(0, idleMs - (performance.now() - start)));
          void navigate(origin + "/").catch(run.loaded.reject);
        }
        await deadline(run.loaded.promise, idleMs + 20_000, "fixture through recording proxy");
        const finish = performance.now() + afterLoadMs;
        const geometry = await deadline(run.geometry.promise, afterLoadMs, "work-area report");
        await sleep(Math.max(0, finish - performance.now()));
        const left = safeBrowsingMs - (performance.now() - run.start);
        if (left > 0) {
          const stop = new AbortController();
          await Promise.race([run.safeBrowsing.promise,
            sleep(left, undefined, { signal: stop.signal }).catch(() => {})]);
          stop.abort();
        }
        const backgroundHosts = [...new Set(traffic.map(entry => entry.host).filter(host => host !== fixtureHost))].sort();
        return { traffic, backgroundHosts, geometry };
      }, run);
    });
  }
  const pipe = results["agentfox-pipe"];
  const reference = results.stock;
  if (!pipe || !reference) return;
  await measurement("background host diff", () => {
    const diff = (a, b) => a.filter(host => !b.includes(host)).map(host => ({ host, ...classify(host) }));
    const result = { onlyAgentFox: diff(pipe.backgroundHosts, reference.backgroundHosts),
      onlyStock: diff(reference.backgroundHosts, pipe.backgroundHosts) };
    // The build carries the official keys, so keyed services must match stock.
    const keyed = /^safebrowsing\.|^sb-ssl\.google\.com$|^location\.services\.mozilla\.com$|^www\.googleapis\.com$/;
    assert.deepEqual(result.onlyStock.filter(entry => keyed.test(entry.host)), [],
      "stock contacted keyed services that AgentFox did not");
    return result;
  });
  await measurement("Weston geometry equal", () => {
    assert.deepEqual(pipe.geometry, reference.geometry, "AgentFox geometry differs from stock");
    const { screen, outerWidth, outerHeight, devicePixelRatio } = reference.geometry;
    assert(outerWidth > 0 && outerHeight > 0 && outerWidth < screen.width && outerHeight < screen.height,
      "expected a normal window smaller than the Weston output");
    assert.deepEqual([screen.availWidth, screen.availHeight, screen.availLeft, screen.availTop],
      [screen.width, screen.height, 0, 0], "unexpected GTK/Wayland work area");
    assert(devicePixelRatio > 0);
    return true;
  });
}

try {
  await measurement("TLS fixture", captureHellos);
  await measurement("HTTP/2 fixture", async () => captureH2(await certificates()));
  if (headed && stock) await measurement("proxy fixture", background);
  assert.deepEqual(errors, [], "network/work-area smoke failures");
} finally {
  for (const socket of sockets) socket.destroy();
  await Promise.all(servers.map(server => new Promise(done => server.close(done))));
  await rm(root, { recursive: true, force: true });
}
