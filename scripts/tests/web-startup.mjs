// Browser acceptance automation only; this file is never bundled into the application.
import assert from 'node:assert/strict';
import {readFile, writeFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
const [modulePath, endpoint, origin, out] = process.argv.slice(2);
const {chromium} = createRequire(import.meta.url)(modulePath);
const browser = await chromium.connectOverCDP(endpoint);
const requests = [], errors = [];
let page;
try {
  const context = await browser.newContext({viewport: {width: 1200, height: 800}});
  await context.route('**/*', route => new URL(route.request().url()).origin === origin
    ? route.continue() : route.abort());
  page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  page.on('response', response => {
    const path = new URL(response.url()).pathname;
    if (path.startsWith('/assets/') || path.startsWith('/wasm/')) {
      requests.push({path, status: response.status(), contentType: response.headers()['content-type']});
    }
  });
  await page.goto(origin, {waitUntil: 'networkidle'});
  await page.getByRole('heading', {name: 'Enter your setup code'}).waitFor();
  const token = (await readFile(`${out}/data/initialization-token`, 'utf8')).trim();
  const code = page.getByLabel('Setup code', {exact: true});
  const continueSetup = page.getByRole('button', {name: 'Continue', exact: true});
  const username = page.getByLabel('Username', {exact: true});
  const passwords = page.locator('input[autocomplete="new-password"]');
  const password = 'disposable browser fixture password';
  await code.fill('incorrect fixture code');
  // Enabled by hydration, not the initial HTML.
  await continueSetup.click();
  await username.fill('fixture');
  await passwords.first().fill(password);
  await passwords.last().fill(password);
  await page.getByRole('button', {name: 'Create administrator', exact: true}).click();
  await page.getByRole('heading', {name: 'Enter your setup code', exact: true}).waitFor();
  const setupFailure = page.getByRole('alert').filter({hasText: "That setup code didn't work."});
  await setupFailure.waitFor();
  assert.equal(await setupFailure.count(), 1);
  assert.equal(await code.inputValue(), 'incorrect fixture code');
  await page.screenshot({path: `${out}/setup-code-rejected.png`});
  await code.fill(token);
  await continueSetup.click();
  assert.equal(await username.inputValue(), 'fixture');
  assert.equal(await passwords.first().inputValue(), password);
  assert.equal(await passwords.last().inputValue(), password);
  const setupResponse = page.waitForResponse(r => r.url() === `${origin}/api/provider/setup/complete`);
  await page.getByRole('button', {name: 'Create administrator', exact: true}).click();
  assert.equal((await setupResponse).status(), 200, 'fixture owner creation');
  await page.getByRole('button', {name: 'Skip for now', exact: true}).click();
  await continueSetup.click();
  await page.getByRole('button', {name: 'Start using Kanto Bot', exact: true}).click();
  await page.getByRole('button', {name: 'Settings', exact: true}).waitFor();
  const status = await context.request.post(`${origin}/api/auth/status`, {headers: {origin}, data: {}});
  assert.equal(status.status(), 200);
  const {authenticated, username: owner, binding} = await status.json();
  assert(authenticated && owner === 'fixture' && binding);
  const logout = await context.request.post(`${origin}/api/auth/logout`, {
    headers: {origin, 'x-kanto-runtime': binding.runtime_id,
      'x-kanto-principal': binding.principal_id, 'x-kanto-session': binding.session_id},
    data: {},
  });
  assert.equal(logout.status(), 200);
  await page.goto(`${origin}/enter`, {waitUntil: 'networkidle'});
  await page.getByRole('heading', {name: 'Welcome back', exact: true}).waitFor();
  await page.screenshot({path: `${out}/login.png`});
  await page.getByLabel('Username', {exact: true}).fill('fixture');
  await page.getByLabel('Password', {exact: true}).fill('incorrect fixture password');
  await page.getByRole('button', {name: 'Sign in', exact: true}).click();
  const signInFailure = page.locator('form [role="alert"]').filter({hasText: 'Username or password is incorrect.'});
  await signInFailure.waitFor();
  assert.equal(await signInFailure.count(), 1);
  await page.screenshot({path: `${out}/sign-in-rejected.png`});
  async function checkClearsOnAttempt(path, button, failure) {
    let release;
    const gate = new Promise(resolve => { release = resolve; });
    await page.route(path, async route => { await gate; await route.continue(); }, {times: 1});
    try {
      await button.click();
      await failure.waitFor({state: 'detached'});
    } finally { release(); }
  }
  const signIn = page.getByRole('button', {name: 'Sign in', exact: true});
  const settings = page.getByRole('button', {name: 'Settings', exact: true});
  await page.getByLabel('Password', {exact: true}).fill(password);
  await checkClearsOnAttempt('**/api/auth/login', signIn, signInFailure);
  await settings.waitFor({timeout: 30000});

  await page.locator('#sidebar-machine').click();
  const signOut = page.locator('#account-sign-out');
  await page.route('**/api/auth/logout', route => route.fulfill({status: 503}), {times: 1});
  await signOut.click();
  const signOutFailure = page.locator('.account-signout [role="alert"]');
  await signOutFailure.waitFor();
  assert.equal(await signOutFailure.count(), 1);
  assert.equal(await signOutFailure.textContent(), "Couldn't sign out.");
  await page.screenshot({path: `${out}/sign-out-rejected.png`});
  await checkClearsOnAttempt('**/api/auth/logout', signOut, signOutFailure);
  const welcome = page.getByRole('heading', {name: 'Welcome back', exact: true});
  const signInPrompt = page.getByRole('dialog', {name: 'Sign in to continue'});
  // An in-flight read can notice the revoked session before sign-out completes.
  await welcome.or(signInPrompt).first().waitFor();
  if (await signInPrompt.isVisible()) {
    await signInPrompt.getByRole('button', {name: 'Close', exact: true}).click();
  }
  await welcome.waitFor();
  console.log('PASS: rejected setup code returns to the code field with inputs kept; sign-in and sign-out feedback appears once and clears before the next response.');
  await username.fill('fixture');
  await page.getByLabel('Password', {exact: true}).fill(password);
  await signIn.click();
  await settings.waitFor({timeout: 30000});
  await page.locator('.composer-stage').evaluate(async element => {
    await Promise.all(element.getAnimations({subtree: true})
      .filter(animation => Number.isFinite(animation.effect.getComputedTiming().iterations))
      .map(animation => animation.finished.catch(() => {})));
  });
  await page.screenshot({path: `${out}/authenticated.png`});
  const styles = await page.locator('body').evaluate(element => ({
    background: getComputedStyle(element).backgroundColor,
    width: element.getBoundingClientRect().width,
  }));
  assert(styles.width > 1000);
  assert(await page.locator('.composer-stage textarea').evaluate(element => element.getBoundingClientRect().width > 500),
    'composer CSS must be applied, not just fetched');
  const wideInput = page.locator('.composer-stage textarea');
  const draft = 'Viewport draft retained across layouts';
  await wideInput.fill(draft);
  const singleLineHeight = await wideInput.evaluate(element => element.getBoundingClientRect().height);
  const compactShell = page.locator('.responsive-web-shell[data-phone="true"]');
  const wideShell = page.locator('.responsive-web-shell[data-phone="false"]');
  await page.setViewportSize({width: 640, height: 720});
  await compactShell.waitFor();
  assert.equal(await page.locator('.composer-stage').count(), 0, 'one application layout, not hidden duplicates');
  assert.equal(await page.locator('.mobile-input-pill textarea').inputValue(), draft);
  const controls = await page.locator('.mobile-top-bar .mobile-top-action, .mobile-top-bar .kanto-workspace-toggle').evaluateAll(elements =>
    elements.map(element => { const r = element.getBoundingClientRect(); return {y:r.y, width:r.width, height:r.height}; }));
  assert.equal(controls.length, 3);
  assert(controls.every(r => r.width >= 44 && r.height >= 44 && Math.abs(r.y - controls[0].y) < 1));
  await page.screenshot({path: `${out}/compact.png`});
  await page.setViewportSize({width: 1200, height: 800});
  await wideShell.locator('.composer-stage').waitFor();
  assert.equal(await page.locator('.mobile-input-pill').count(), 0, 'one application layout, not hidden duplicates');
  assert.equal(await page.locator('.composer-stage textarea').inputValue(), draft);
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  await page.getByRole('heading', {name: 'General', exact: true}).waitFor();
  await page.setViewportSize({width: 640, height: 720});
  await page.screenshot({path: `${out}/compact-settings.png`});
  await page.setViewportSize({width: 1200, height: 800});
  await page.getByRole('heading', {name: 'General', exact: true}).waitFor();
  await page.getByRole('button', {name: 'Back to app', exact: true}).click();
  await page.locator('.composer-stage').waitFor();
  assert.equal(await page.locator('.composer-stage textarea').inputValue(), draft);
  // A narrow first hydration must also reconcile the shared SSR default safely.
  await page.setViewportSize({width: 360, height: 720});
  await page.reload({waitUntil: 'domcontentloaded'});
  await compactShell.waitFor();
  assert.equal(await page.locator('.composer-stage').count(), 0);
  await page.screenshot({path: `${out}/initial-compact.png`});
  const longDraft = 'Measured wrapping keeps every word reachable without covering the toolbar. '.repeat(20);
  const compactInput = page.locator('.mobile-input-pill textarea');
  await compactInput.fill(longDraft);
  const field = await compactInput.evaluate(element => ({
    height: element.getBoundingClientRect().height, bottom: element.getBoundingClientRect().bottom,
    scrollHeight: element.scrollHeight, clientHeight: element.clientHeight,
    scrollWidth: element.scrollWidth, clientWidth: element.clientWidth,
    toolbarTop: document.querySelector('.mobile-toolbar-row').getBoundingClientRect().top,
  }));
  assert(field.height > 100 && field.height <= 264, 'measured, bounded compact growth');
  assert(field.scrollHeight > field.clientHeight && field.scrollWidth <= field.clientWidth + 1, 'wrapped internal scrolling');
  assert(field.bottom <= field.toolbarTop, 'text must not cover the toolbar');
  await compactInput.press('Control+End');
  await page.keyboard.insertText(' END');
  const {scrollTop, clientHeight, scrollHeight} = await compactInput.evaluate(element => ({
    scrollTop: element.scrollTop, clientHeight: element.clientHeight, scrollHeight: element.scrollHeight,
  }));
  const gap = scrollHeight - clientHeight - scrollTop;
  console.log(`Compact long draft: scrollTop=${scrollTop}, clientHeight=${clientHeight}, scrollHeight=${scrollHeight}, gap=${gap}`);
  await page.screenshot({path: `${out}/compact-long-input.png`});
  assert(scrollTop > 0 && gap <= 1, 'caret stays at the bottom of the compact composer');
  await page.setViewportSize({width: 1200, height: 800});
  await wideInput.waitFor();
  assert.equal(await wideInput.inputValue(), `${longDraft} END`);
  const longWideHeight = await wideInput.evaluate(element => element.getBoundingClientRect().height);
  assert(longWideHeight > singleLineHeight && longWideHeight <= 200, 'wide composer grows within its limit');
  await wideInput.fill('Shortened draft');
  const shortWideHeight = await wideInput.evaluate(element => element.getBoundingClientRect().height);
  assert.equal(shortWideHeight, singleLineHeight, 'composer returns to its single-line size after replacement');
  // Release DX hashes the JS loader into /assets; debug serves it under /wasm.
  assert(requests.some(r => r.path.endsWith('.js')), 'browser loaded the JS module');
  assert(requests.some(r => r.path.endsWith('.wasm')));
  assert(requests.some(r => r.path.endsWith('.css')));
  for (const request of requests) {
    assert.equal(request.status, 200, JSON.stringify(request));
    const mime = request.path.endsWith('.js') ? 'javascript'
      : request.path.endsWith('.wasm') ? 'application/wasm'
      : request.path.endsWith('.css') ? 'text/css'
      : request.path.endsWith('.woff2') ? 'font/woff2' : 'image/';
    assert(request.contentType?.includes(mime), JSON.stringify(request));
  }
  assert.deepEqual(errors, [], 'browser module/hydration exceptions');
  for (const path of ['/assets/missing.js', '/wasm/missing.wasm']) {
    const response = await context.request.get(`${origin}${path}`, {maxRedirects: 0});
    assert.equal(response.status(), 404);
  }
  console.log('PASS: real browser loads JS/Wasm/CSS, hydrates setup, rejects bad login and signs in. No live provider calls.');
} catch (error) {
  if (page) await page.screenshot({path: `${out}/failure.png`, timeout: 5000}).catch(() => {});
  throw error;
} finally {
  try {
    await writeFile(`${out}/browser-evidence.json`, JSON.stringify({requests, errors}, null, 2));
  } catch (error) {
    console.error('Could not write browser diagnostics:', error);
  }
  try {
    // Closing a CDP connection alone does not shut down the owned browser.
    const session = await browser.newBrowserCDPSession();
    await session.send('Browser.close');
  } catch {
    // Chromium may disconnect while shutting down; the runner verifies exit.
  } finally {
    await browser.close();
  }
}
