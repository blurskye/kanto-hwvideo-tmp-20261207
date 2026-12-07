// Shared process and session setup for production-bundle browser fixtures.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:net';
import {mkdir, open} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';

export async function startDaemon({bundle, root, mode, machineName}) {
  assert(mode === 'standalone' || mode === 'managed');
  const reservation = createServer();
  await new Promise((resolve, reject) => {
    reservation.once('error', reject);
    reservation.listen(0, '127.0.0.1', resolve);
  });
  const port = reservation.address().port;
  await new Promise((resolve, reject) => reservation.close(error => error ? reject(error) : resolve()));
  const host = mode === 'standalone' ? '127.0.0.1' : 'localhost';
  const origin = `http://${host}:${port}`;
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    ['PATH', 'LANG', 'LC_ALL', 'SSL_CERT_FILE', 'NIX_SSL_CERT_FILE', 'LD_LIBRARY_PATH'].includes(key)));
  for (const key of ['HOME', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME', 'XDG_RUNTIME_DIR']) {
    env[key] = join(root, key.toLowerCase());
    await mkdir(env[key], {mode: 0o700});
  }
  Object.assign(env, {
    KANTO_DATA_DIR: join(root, 'data'), DIOXUS_PUBLIC_PATH: join(bundle, 'public'),
    IP: '127.0.0.1', PORT: String(port), KANTO_DAEMON_PORT: String(port),
    KANTO_PUBLIC_ORIGIN: origin,
    NO_PROXY: 'localhost,127.0.0.1,::1',
  });
  if (machineName) env.KANTO_SERVER_NAME = machineName;

  const log = await open(join(root, 'daemon.log'), 'w');
  const binary = mode === 'managed' ? 'kanto-daemon' : 'server';
  const argument = mode === 'managed' ? '--managed-daemon' : '--standalone';
  let child;
  try {
    child = spawn(join(bundle, binary), [argument], {
      cwd: bundle, env, stdio: ['ignore', log.fd, log.fd],
    });
  } catch (error) {
    await log.close();
    throw error;
  }
  let outcome;
  let childError;
  const ended = new Promise(resolve => {
    child.on('error', error => {
      childError = error;
      if (!child.pid) resolve(outcome = {error});
    });
    child.once('exit', (code, signal) => resolve(outcome = {code, signal}));
  });
  const stop = async () => {
    try {
      for (const signal of ['SIGTERM', 'SIGKILL']) {
        if (outcome) break;
        child.kill(signal);
        await Promise.race([ended, delay(5000, undefined, {ref: false})]);
      }
      assert(outcome, 'Disposable daemon did not exit after SIGKILL');
    } finally {
      await log.close();
    }
  };
  try {
    const deadline = Date.now() + 30000;
    while (Date.now() < deadline) {
      if (outcome || childError) {
        throw Error(`Disposable daemon exited: ${childError ?? JSON.stringify(outcome)}; inspect daemon.log`);
      }
      let response;
      try { response = await fetch(origin, {signal: AbortSignal.timeout(1000)}); } catch {}
      await response?.body?.cancel();
      if (response?.ok && !outcome) return {origin, stop, stopped: () => outcome !== undefined};
      await delay(100);
    }
    throw Error('Disposable daemon startup timed out; inspect daemon.log');
  } catch (error) {
    await stop();
    throw error;
  }
}

export async function sessionRequest(page, path, body = {}, bound = true) {
  return page.evaluate(async ({path, body, bound}) => {
    const headers = {'Content-Type': 'application/json'};
    if (bound) {
      const status = await fetch('/api/auth/status', {method: 'POST', headers, body: '{}'});
      const {binding} = await status.json();
      if (!status.ok || !binding) throw Error('Fixture session is not bound');
      headers['x-kanto-runtime'] = binding.runtime_id;
      headers['x-kanto-principal'] = binding.principal_id;
      headers['x-kanto-session'] = binding.session_id;
    }
    const response = await fetch(path, {method: 'POST', headers, body: JSON.stringify(body)});
    return {status: response.status, value: await response.json()};
  }, {path, body, bound});
}

// Reads also use POST. Match method and exact path; new effectful routes must
// never reach a no-inference fixture just because they share its origin.
const sessionPosts = new Set([
  '/api/auth/status', '/api/auth/login', '/api/setup/status', '/api/provider/setup/status',
  '/api/provider/setup/complete', '/api/events', '/api/attention/list',
  '/api/app/configuration/load', '/api/app/preferences/load', '/api/app/runtime/default/load',
  '/api/app/agents', '/api/app/chats', '/api/app/projects',
  '/api/bots/list', '/api/bots/changes/list', '/api/conversations/page', '/api/conversations/project',
  '/api/workspaces/list', '/api/workspaces/selected', '/api/provider/accounts/list',
  '/api/provider/models', '/api/provider/pools/list', '/api/machines/connection',
  '/api/extensions/list', '/api/settings/extensions/list', '/api/settings/notifications/page',
  '/api/browser/profiles',
]);

export function withoutInference(origin, errors, allowedPosts, intercept = route => route.continue()) {
  const allowed = new Set([...sessionPosts, ...allowedPosts]);
  return async route => {
    const request = route.request();
    const {origin: target, pathname} = new URL(request.url());
    if (target !== origin) return route.abort();
    const method = request.method();
    if (method === 'POST') {
      if (allowed.has(pathname)) return intercept(route, pathname);
      // Wide startup opens its disposable blank browser, but this endpoint
      // also accepts navigation and input. Do not allow the whole endpoint.
      if (pathname === '/api/browser/session') {
        let action;
        try { action = request.postDataJSON()?.request?.action?.action; } catch {}
        if (action === 'open') return intercept(route, pathname);
      }
    }
    if ((method === 'GET' || method === 'HEAD') && !/^\/api(?:\/|$)/.test(pathname)) {
      return route.continue();
    }
    errors.push(`Unexpected fixture request blocked: ${method} ${pathname}`);
    return route.abort();
  };
}
