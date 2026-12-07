// Real Rust composer + production bundle + disposable daemon. No inference or user data.
// node scripts/tests/web-attachments.mjs PLAYWRIGHT CHROME BUNDLE OUT
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {spawn} from 'node:child_process';
import {createServer} from 'node:net';
import {createHash} from 'node:crypto';
import {mkdir, mkdtemp, readFile, writeFile, open} from 'node:fs/promises';
import {resolve, join} from 'node:path';
const [modulePath, executablePath, bundleArg, outArg] = process.argv.slice(2);
assert(modulePath && executablePath && bundleArg && outArg);
const bundle = resolve(bundleArg), out = resolve(outArg);
await mkdir(out, {recursive: true});
const root = await mkdtemp(join(out, 'kanto-files-'));
await mkdir(join(root, 'home'));
await mkdir(join(root, 'project'));
const reservation = createServer();
await new Promise(r => reservation.listen(0, '127.0.0.1', r));
const port = reservation.address().port;
await new Promise(r => reservation.close(r));
const origin = `http://127.0.0.1:${port}`;
const env = {...process.env};
for (const key of Object.keys(env)) if (key.startsWith('KANTO_')) delete env[key];
Object.assign(env, {HOME: join(root, 'home'), KANTO_DATA_DIR: join(root, 'data'),
  XDG_DATA_HOME: join(root, 'home/data'), XDG_CONFIG_HOME: join(root, 'home/config'),
  XDG_CACHE_HOME: join(root, 'home/cache'), DIOXUS_PUBLIC_PATH: join(bundle, 'public'), IP: '127.0.0.1', PORT: String(port)});
const log = await open(join(root, 'daemon.log'), 'w');
const daemon = spawn(join(bundle, 'server'), [], {cwd: bundle, env, stdio: ['ignore', log.fd, log.fd]});
const delay = ms => new Promise(r => setTimeout(r, ms));
let browser, page, release;
const errors = [], evidence = [];
const waitRelease = async () => {
  const deadline = Date.now() + 20000;
  while (!release) { assert(Date.now() < deadline, 'Upload never reached the held chunk'); await delay(10); }
};
const request = async (path, body = {}, bound = true) => page.evaluate(async ({path, body, bound}) => {
  const headers = {'Content-Type': 'application/json'};
  if (bound) {
    const status = await fetch('/api/auth/status', {method: 'POST', headers, body: '{}'});
    const {binding} = await status.json();
    if (!binding) throw Error('Fixture session not bound');
    headers['x-kanto-runtime'] = binding.runtime_id;
    headers['x-kanto-principal'] = binding.principal_id;
    headers['x-kanto-session'] = binding.session_id;
  }
  const response = await fetch(path, {method: 'POST', headers, body: JSON.stringify(body)});
  return {status: response.status, value: await response.json()};
}, {path, body, bound});
const button = name => page.getByRole('button', {name, exact: true});
const screen = name => page.screenshot({path: join(root, `${name}.png`), fullPage: true});
const hydrated = () => page.waitForFunction(() => {
  const policy = document.getElementById('kanto-appearance-policy');
  return policy && !policy.textContent.includes('prefers-color-scheme');
});
try {
  for (let i = 0; i < 300; i++) {
    assert.equal(daemon.exitCode, null);
    try { if ((await fetch(origin)).ok) break; } catch {}
    if (i === 299) throw Error('Disposable daemon failed to start');
    await delay(100);
  }
  const {chromium} = createRequire(import.meta.url)(modulePath);
  browser = await chromium.launch({executablePath, headless: true});
  const context = await browser.newContext({viewport: {width: 1280, height: 900}, colorScheme: 'dark'});
  let pauseNext = false, rejectNext = false, chunks = 0, passChunks = 0;
  await context.route('**/*', async route => {
    const url = new URL(route.request().url());
    if (['/api/v2/agent/run/start', '/api/v2/tasks/submit', '/api/agent/run/start', '/api/tasks/submit'].includes(url.pathname)) { errors.push('Unexpected inference blocked'); return route.abort(); }
    if (url.origin !== origin) return route.abort();
    if (url.pathname === '/api/attachments/append') {
      chunks++;
      if (rejectNext) { rejectNext = false; return route.fulfill({status: 400, body: 'Disposable attachment rejection'}); }
      if (pauseNext && passChunks-- <= 0) { pauseNext = false; passChunks = 0; await new Promise(r => { release = r; }); }
    }
    return route.continue();
  });
  page = await context.newPage();
  page.on('pageerror', e => errors.push(String(e)));
  await page.goto(origin);
  const token = (await readFile(join(root, 'data/initialization-token'), 'utf8')).trim();
  assert.equal((await request('/api/provider/setup/complete', {request: {initialization_token: token,
    username: 'file-fixture', password: 'disposable file fixture password'}}, false)).status, 200);
  await page.goto(origin);
  if (await page.locator('input[autocomplete="current-password"]').count()) {
    await page.locator('input[autocomplete="username"]').fill('file-fixture');
    await page.locator('input[autocomplete="current-password"]').fill('disposable file fixture password');
    await button('Sign in').click();
  }
  await button('Settings').waitFor();
  const selected = await request('/api/projects/open', {target: {Directory: join(root, 'project')}, chat_id: null});
  assert.equal(selected.status, 200);
  const project = selected.value.directory.id;
  for (const width of [1280, 393]) {
    await page.setViewportSize({width, height: width === 1280 ? 900 : 852});
    await page.goto(origin);
    await hydrated();
    const composer = page.getByRole('textbox', {name: 'Message Kanto Bot', exact: true});
    await composer.fill(`Preserve draft ${width}`);
    const choose = async file => {
      await button(width < 760 ? 'Composer and runtime controls' : 'Add files').click();
      await page.getByLabel('Attach files', {exact: true}).setInputFiles(file);
    };
    const bytes = Buffer.alloc(2 * 1024 * 1024 + 7);
    for (let i = 0; i < bytes.length; i++) bytes[i] = i % 251;
    const name = `fixture-${width}.mp4`;
    pauseNext = true;
    await choose({name, mimeType: 'video/mp4', buffer: bytes});
    await page.locator('.attachment-progress').waitFor();
    await button('Wait for attachments to finish').waitFor();
    assert(await button('Wait for attachments to finish').isDisabled());
    await waitRelease();
    const finished = page.waitForResponse(r => r.url().endsWith('/api/attachments/finish'));
    release(); release = undefined;
    assert.equal((await finished).status(), 200);
    await button(`Remove ${name}`).waitFor();
    assert.equal(await composer.inputValue(), `Preserve draft ${width}`);
    const rows = await request('/api/attachments/list', {project_directory_id: project});
    assert.equal(rows.status, 200);
    const file = rows.value.find(a => a.file.name === name);
    assert(file);
    assert.equal(file.sha256, createHash('sha256').update(bytes).digest('hex'));
    assert.equal(file.file.size, bytes.length);
    assert.equal(file.file.content_type, 'video/mp4');
    await screen(`attached-${width}`);
    await button(`Remove ${name}`).click();
    assert.equal(await composer.inputValue(), `Preserve draft ${width}`);
    assert((await request('/api/attachments/list', {project_directory_id: project})).value.some(a => a.file.id === file.file.id));
    // Delayed success belongs to the old draft, never a new conversation.
    pauseNext = true;
    const lateName = `late-${width}.bin`;
    await choose({name: lateName, mimeType: 'application/octet-stream', buffer: Buffer.from([255, 0, 1, 2])});
    await page.locator('.attachment-progress').waitFor();
    await button('New chat').click();
    await composer.fill(`Newer draft ${width}`);
    await waitRelease();
    const lateFinished = page.waitForResponse(r => r.url().endsWith('/api/attachments/finish'));
    release(); release = undefined;
    assert.equal((await lateFinished).status(), 200);
    assert.equal(await page.getByText(/this draft was not changed/).count(), 0);
    assert.equal(await button(`Remove ${lateName}`).count(), 0);
    assert.equal(await composer.inputValue(), `Newer draft ${width}`);
    await screen(`retained-${width}`);
    // Actual image files through the production picker/transport, not fixture DOM.
    const imageBytes = Buffer.from(await page.evaluate(() => {
      const canvas = document.createElement('canvas'); canvas.width = 640; canvas.height = 480;
      const c = canvas.getContext('2d');
      c.fillStyle = '#cbd5cf'; c.fillRect(0, 0, 640, 480);
      c.fillStyle = '#f1e8c5'; c.beginPath(); c.arc(460, 115, 56, 0, Math.PI * 2); c.fill();
      c.fillStyle = '#738f83'; c.beginPath(); c.moveTo(0, 410); c.lineTo(240, 120); c.lineTo(570, 480); c.lineTo(0, 480); c.fill();
      c.fillStyle = '#344b42'; c.beginPath(); c.moveTo(240, 480); c.lineTo(460, 220); c.lineTo(640, 430); c.lineTo(640, 480); c.fill();
      const pixels = c.getImageData(0, 0, 640, 480); let seed = 7;
      for (let p = 0; p < pixels.data.length; p += 4) for (let channel = 0; channel < 3; channel++) {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        pixels.data[p + channel] += (seed >>> 28) - 8;
      }
      c.putImageData(pixels, 0, 0);
      return canvas.toDataURL('image/png').split(',')[1];
    }), 'base64');
    assert(imageBytes.length > 256 * 1024, 'Image must exercise acknowledged intermediate progress');
    const imageNames = [1, 2, 3].map(i => `landscape-${width}-${i}.png`);
    for (const imageName of imageNames.slice(0, 2)) {
      const response = page.waitForResponse(r => r.url().endsWith('/api/attachments/finish'));
      await choose({name: imageName, mimeType: 'image/png', buffer: imageBytes});
      assert.equal((await response).status(), 200);
      await page.locator('.attachment-progress').waitFor({state: 'detached'});
    }
    pauseNext = true; passChunks = 1;
    await choose({name: imageNames[2], mimeType: 'image/png', buffer: imageBytes});
    await waitRelease();
    await page.waitForFunction(() => {
      const images = [...document.querySelectorAll('.attachment-thumbnail')];
      return images.length === 3 && images.every(i => i.complete && i.naturalWidth === 640);
    });
    assert.equal(await page.locator('.attachment-progress').count(), 1);
    await page.getByRole('status', {name: /^Uploading [1-9]\d?%$/}).waitFor();
    assert.equal(await page.getByText(/Up to 25 MiB|a run can use 16 files|Files stay in the selected project/).count(), 0);
    const tiles = await page.locator('.attachment-image').evaluateAll(nodes => nodes.map(node => {
      const r = node.getBoundingClientRect(), x = node.querySelector('button').getBoundingClientRect();
      return {x: r.x, y: r.y, width: r.width, height: r.height, removeWidth: x.width, removeHeight: x.height};
    }));
    assert.equal(tiles.length, 3);
    for (const t of tiles) {
      assert(Math.abs(t.width - t.height) < 1, 'Photo tiles must be square');
      assert(t.width >= 90 && t.width <= 110, 'Compact image previews, not filename chips');
      assert(t.removeWidth >= 43.5 && t.removeHeight >= 43.5, 'Removal remains reachable at UI zoom');
      assert(t.x >= 0 && t.x + t.width <= width && t.y + t.height <= (width === 1280 ? 900 : 852));
    }
    await screen(`image-progress-${width}`);
    const imageFinished = page.waitForResponse(r => r.url().endsWith('/api/attachments/finish'));
    release(); release = undefined;
    assert.equal((await imageFinished).status(), 200);
    await page.locator('.attachment-progress').waitFor({state: 'detached'});
    assert.equal(await page.getByText(/this draft was not changed/).count(), 0);
    assert.equal(await composer.inputValue(), `Newer draft ${width}`);
    await screen(`images-ready-${width}`);
    for (const imageName of imageNames) await button(`Remove ${imageName}`).click();
    assert.equal(await page.locator('.attachment-thumbnail').count(), 0);
    // Removal during a held upload clears its tile/interlock immediately and
    // cancels transport after the outstanding request returns; no file is published.
    pauseNext = true;
    const cancelledName = `cancelled-${width}.png`;
    await choose({name: cancelledName, mimeType: 'image/png', buffer: imageBytes});
    await waitRelease();
    await button(`Remove ${cancelledName}`).click();
    assert.equal(await page.locator('.attachment-progress').count(), 0);
    assert.equal(await button('Wait for attachments to finish').count(), 0);
    const cancelled = page.waitForResponse(r => r.url().endsWith('/api/attachments/cancel'));
    release(); release = undefined;
    assert.equal((await cancelled).status(), 200);
    assert(!(await request('/api/attachments/list', {project_directory_id: project})).value.some(a => a.file.name === cancelledName));
    assert.equal(await composer.inputValue(), `Newer draft ${width}`);
    rejectNext = true;
    const rejectedName = `rejected-${width}.png`;
    await choose({name: rejectedName, mimeType: 'image/png', buffer: imageBytes});
    await page.getByRole('status', {name: 'Upload failed', exact: true}).waitFor();
    assert.equal(await composer.inputValue(), `Newer draft ${width}`);
    assert.equal(await page.getByText(/this draft was not changed/).count(), 0);
    await screen(`image-error-${width}`);
    await button(`Remove ${rejectedName}`).click();
    await page.getByRole('status', {name: 'Upload failed', exact: true}).waitFor({state: 'hidden'});
    assert(!(await request('/api/attachments/list', {project_directory_id: project})).value.some(a => a.file.name === rejectedName));
    // Reattach without a local Blob URL: use the authenticated, bounded raster
    // projection instead of assembling the original image in the renderer heap.
    const savedImage = (await request('/api/attachments/list', {project_directory_id: project})).value.find(a => a.file.name === imageNames[0]);
    await button(width < 760 ? 'Composer and runtime controls' : 'Add files').click();
    await button('Saved files').click();
    const restored = page.waitForResponse(r => r.url().endsWith('/api/attachments/preview'));
    await page.locator(`span[title="${savedImage.file.id}"]`).locator('..').getByRole('button', {name: 'Attach', exact: true}).click();
    assert.equal((await restored).status(), 200);
    if (width < 760) {
      const scrim = page.locator('.mobile-composer-scrim');
      if (await page.getByRole('dialog', {name: 'Composer and runtime', exact: true}).isVisible()) {
        await scrim.click({position: {x: 8, y: 8}});
      }
      await page.getByRole('dialog', {name: 'Composer and runtime', exact: true}).waitFor({state: 'hidden'});
    } else {
      const backdrop = button('Close file menu');
      const bounds = await backdrop.boundingBox();
      await backdrop.click({position: {x: bounds.width - 16, y: bounds.height / 2}});
      await page.getByRole('dialog', {name: 'Composer files', exact: true}).waitFor({state: 'hidden'});
    }
    await page.waitForFunction(() => {
      const image = document.querySelector('.attachment-thumbnail');
      return image?.complete && image.naturalWidth === 256;
    });
    await screen(`image-restored-${width}`);
    await button(`Remove ${imageNames[0]}`).click();
    assert.equal(await composer.inputValue(), `Newer draft ${width}`);
    evidence.push({width, bytes: bytes.length, sha256: file.sha256, byteIntegrity: true, uploadBlocksSend: true,
      draftPreserved: true, detachKeepsFile: true, lateSuccessDoesNotRetarget: true,
      decodedImagePreviews: 3, restoredBoundedPreview: true, perFileFailure: true, perFileProgress: true, immediateCancellation: true, noWarningWall: true, tiles});
  }
  assert(chunks > 4);
  assert.deepEqual(errors, []);
  await writeFile(join(root, 'result.json'), JSON.stringify({passed: true, chunks, evidence, errors,
    serverHash: createHash('sha256').update(await readFile(join(bundle, 'server'))).digest('hex')}, null, 2));
  console.log(`PASS: attachment composer/upload/integrity/retention at both widths: ${root}`);
} catch (error) {
  if (page) { await screen('failure').catch(() => {}); await writeFile(join(root, 'failure.html'), await page.content()).catch(() => {}); }
  await writeFile(join(root, 'failure.txt'), String(error));
  throw error;
} finally {
  release?.();
  await browser?.close();
  if (daemon.exitCode === null) {
    daemon.kill('SIGTERM');
    for (let i = 0; i < 50 && daemon.exitCode === null; i++) await delay(100);
    if (daemon.exitCode === null) daemon.kill('SIGKILL');
  }
  await log.close();
}
