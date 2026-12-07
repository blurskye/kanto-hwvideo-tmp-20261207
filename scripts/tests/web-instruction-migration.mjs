// Fresh production-bundle acceptance against an owned, empty daemon. No mocks,
// inference, real user data, or persistent browser profile. Requires Playwright.
// node scripts/tests/web-instruction-migration.mjs PLAYWRIGHT_MODULE CHROME BUNDLE OUT
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {createHash} from 'node:crypto';
import {mkdir, mkdtemp, readFile, writeFile} from 'node:fs/promises';
import {resolve, join} from 'node:path';
import {sessionRequest, startDaemon, withoutInference} from './web-fixture.mjs';

const [modulePath, executablePath, bundleArg, outArg] = process.argv.slice(2);
assert(modulePath && executablePath && bundleArg && outArg, 'Expected PLAYWRIGHT_MODULE CHROME BUNDLE OUT');
const bundle = resolve(bundleArg), out = resolve(outArg);
await mkdir(out, {recursive: true});
const root = await mkdtemp(join(out, 'kanto-instructions-'));
let daemon, origin, browser, page;
const errors = [], evidence = [];
const delay = ms => new Promise(r => setTimeout(r, ms));
const request = (...args) => sessionRequest(page, ...args);
const load = async () => {
  const result = await request('/api/app/configuration/load');
  assert.equal(result.status, 200);
  return result.value;
};
const save = async configuration => {
  const result = await request('/api/app/configuration/save', {configuration});
  assert.equal(result.status, 200);
  return result.value;
};
const listBots = async () => {
  const bots = [];
  let after = null;
  do {
    const result = await request('/api/bots/list', {after});
    assert.equal(result.status, 200);
    bots.push(...result.value.bots);
    after = result.value.next;
  } while (after !== null);
  return bots;
};
const screen = name => page.screenshot({path: join(root, `${name}.png`), fullPage: true});
const button = name => page.getByRole('button', {name, exact: true});
const settle = async expression => page.waitForFunction(expression, null, {timeout: 20000});
// The appearance policy switches from SSR media queries to resolved Rust state
// after hydration; never edit a server-rendered control that hydration replaces.
const hydrated = () => settle("(()=>{const p=document.getElementById('kanto-appearance-policy');return p&&!p.textContent.includes('prefers-color-scheme')})()");
const navigate = async path => { await page.goto(origin + path); await hydrated(); };
const reloadPage = async () => { await page.reload(); await hydrated(); };
const chooseAgent = async panel => {
  await hydrated();
  await panel.getByRole('combobox', {name: /^Move to agent/}).selectOption(targetAgent);
};
let targetAgent;

try {
  daemon = await startDaemon({bundle, root, mode: 'standalone', machineName: 'Fixture workstation'});
  origin = daemon.origin;
  const {chromium} = createRequire(import.meta.url)(modulePath);
  browser = await chromium.launch({executablePath, headless: true});
  const context = await browser.newContext({viewport: {width: 1280, height: 900}, serviceWorkers: 'block'});
  await context.route('**/*', withoutInference(origin, errors, [
    '/api/app/configuration/save', '/api/app/configuration/operations/submit',
    '/api/app/configuration/operations/status', '/api/bots/create', '/api/bots/update',
    '/api/settings/agents/files',
  ]));
  page = await context.newPage();
  page.on('pageerror', error => errors.push(String(error)));
  await page.goto(origin);
  const token = (await readFile(join(root, 'data', 'initialization-token'), 'utf8')).trim();
  const setup = await request('/api/provider/setup/complete', {request: {
    initialization_token: token, username: 'instruction-fixture', password: 'disposable instruction fixture password',
  }}, false);
  assert.equal(setup.status, 200, 'First-owner setup must use the fixture initialization token');
  await page.goto(origin);
  // Setup may require ordinary sign-in; never inject app state or auth success.
  if (await page.locator('input[autocomplete="current-password"]').count()) {
    await page.locator('input[autocomplete="username"]').fill('instruction-fixture');
    await page.locator('input[autocomplete="current-password"]').fill('disposable instruction fixture password');
    await button('Sign in').click();
  }
  await settle("!!document.querySelector('button[aria-label=Settings]')");
  const initial = await load();
  assert.equal(initial.machine_name, 'Fixture workstation');
  while (initial.agents.length < 2) {
    const id = `instruction-fixture-${initial.agents.length}`;
    initial.agents.push({id, name: id, is_main_agent: true, is_subagent: false,
      description: '', icon: 'agent', provider: '', model: '', default_thinking_variant: 'Default', prompt: '', tail: null});
  }
  initial.agents[1].is_main_agent = true;
  initial.agents[1].provider = 'different-profile-provider';
  initial.agents[1].model = 'different-profile-model';
  await save(initial);
  targetAgent = initial.agents[0].id;

  for (const width of [1280, 393]) {
    await page.setViewportSize({width, height: width === 1280 ? 900 : 852});
    const seeded = await load();
    seeded.preferences.prompts.agents[seeded.agents[0].id] = { remind_every: 1, blocks: [{
      id: 'personal-instructions', name: 'Personal instructions', kind: 'text', part: 'system',
      on: true, body: `Shared fixture rule ${width}.`, from: null,
    }] };
    seeded.agents[0].prompt = `Agent fixture rule ${width}.`;
    const before = await save(seeded);
    await navigate('/settings');
    await button('Rename machine').click();
    const machineName = page.getByRole('textbox', {name: 'Machine name', exact: true});
    await machineName.waitFor();
    const renameDialog = page.getByRole('dialog', {name: 'Rename machine', exact: true});
    assert.equal(await machineName.inputValue(), before.machine_name, 'Root settings prefill the daemon name');
    assert.equal(await button('Personalization').count(), 0);
    await screen(`machine-root-${width}`);
    assert.equal(await page.locator('textarea:not([inert] textarea)').count(), 0,
      'General preferences must not expose a prompt editor');
    await navigate('/settings/agents');
    const panel = page.getByRole('region', {name: 'Move shared instructions'});
    await panel.waitFor();
    await chooseAgent(panel);
    await button('Preview move').press('Enter');
    const combined = `${before.preferences.prompts.agents[before.agents[0].id].blocks[0].body}\n\n${before.agents[0].prompt}`;
    assert.equal(await panel.getByLabel('Agent instructions after move', {exact: true}).inputValue(), combined);
    assert(await panel.getByLabel('Existing shared instructions', {exact: true}).evaluate(e => e.readOnly));
    assert.deepEqual(await load(), before, 'Preview cannot persist anything');
    await screen(`preview-${width}`);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'Horizontal overflow');
    // Leaving the route without confirmation must preserve both source fields.
    await navigate('/settings');
    assert.deepEqual(await load(), before);
    await navigate('/settings/agents');
    await chooseAgent(panel);
    await button('Preview move').click();
    // A different authenticated client edits the shared configuration after preview.
    const competing = structuredClone(before);
    competing.preferences.display_name = `Concurrent owner edit ${width}`;
    const winner = await save(competing);
    const submits = [];
    const submitRoute = '/api/app/configuration/operations/submit';
    const isSubmit = req => new URL(req.url()).pathname === submitRoute && req.method() === 'POST';
    const count = req => { if (isSubmit(req)) submits.push(req.postDataJSON().submitted); };
    page.on('request', count);
    const response = page.waitForResponse(r => isSubmit(r.request()));
    await button('Confirm move to agent').click();
    const rejected = await response;
    assert.equal(rejected.status(), 200);
    const original = rejected.request().postDataJSON().submitted;
    assert.equal(original.configuration.revision, before.revision);
    assert.equal(original.configuration.agents[0].prompt, combined);
    assert.deepEqual((await rejected.json()).Rejected, {
      reference: original.reference, expected_revision: before.revision, reason: 'conflict',
    });
    await panel.getByText(/^The settings changed\./).waitFor();
    await delay(400);
    page.off('request', count);
    assert.deepEqual(submits, [original], 'Conflict must not trigger automatic retries');
    const saves = submits.length;
    assert.deepEqual(await load(), winner, 'Rejected move cannot partially change source or target');
    await screen(`conflict-${width}`);
    // Reload, review, then commit via the actual Rust component.
    await reloadPage();
    await chooseAgent(panel);
    await button('Preview move').click();
    await button('Confirm move to agent').click();
    await panel.waitFor({state: 'hidden'});
    const moved = await load();
    const expected = structuredClone(winner);
    expected.revision++;
    delete expected.preferences.prompts.agents[expected.agents[0].id];
    expected.agents[0].prompt = combined;
    assert.deepEqual(moved, expected, 'Exactly source and selected agent must change in one revision');
    const stale = await request('/api/app/configuration/save', {configuration: winner});
    assert.equal(stale.status, 409);
    assert.deepEqual(await load(), moved);
    await reloadPage();
    await button('Manage agents').waitFor();
    assert.equal(await panel.count(), 0, 'Confirmed migration remains gone after reload');
    await screen(`moved-${width}`);
    // A later machine rename must not resurrect instructions or overwrite the owner name.
    await navigate('/settings');
    await button('Rename machine').click();
    const rename = renameDialog.getByRole('button', {name: 'Rename', exact: true});
    await machineName.fill('   ');
    assert(await rename.isDisabled());
    assert.equal(await machineName.getAttribute('maxlength'), '64');
    await machineName.fill(`  Workstation ${width}  `);
    await rename.click();
    await renameDialog.waitFor({state: 'hidden'});
    const final = await load();
    assert.equal(final.preferences.prompts.agents[final.agents[0].id], undefined);
    assert.equal(final.agents[0].prompt, combined);
    assert.equal(final.preferences.display_name, winner.preferences.display_name);
    assert.equal(final.machine_name, `Workstation ${width}`);
    await reloadPage();
    await button('Rename machine').click();
    assert.equal(await machineName.inputValue(), final.machine_name, 'Rename persists across reload');
    await screen(`machine-renamed-${width}`);
    // Bot identity works before a provider is connected. An existing model pin
    // is not permission to replace it when the user picks another specialist.
    const phone = width < 760;
    const pinned = {name: `Pinned bot ${width}`, icon: '🔭', instructions: 'Keep exact bot instructions.',
      agent_id: targetAgent, provider: 'offline-fixture', model: 'keep-model', thinking_variant: 'High',
      ask_first: ['commands']};
    const created = await request('/api/bots/create', {draft: pinned});
    assert.equal(created.status, 200);
    assert.deepEqual(created.value.ask_first, pinned.ask_first);
    const openBots = async () => {
      await navigate('/');
      if (phone) await button('Open navigation').click();
      await page.getByRole('tab', {name: 'Bots', exact: true}).click();
    };
    const editorNamed = name => page.getByRole(phone ? 'dialog' : 'region', {name, exact: true});
    const editBot = async name => {
      await openBots();
      if (phone) await button(`Open ${name}`).click();
      await button(`Edit ${name}`).click();
      return editorNamed(name);
    };
    const getBot = async () => {
      const savedBots = await request('/api/bots/list');
      assert.equal(savedBots.status, 200);
      return savedBots.value.find(bot => bot.id === created.value.id);
    };
    const trigger = (editor, name) => editor.getByRole('button', {name, exact: true});
    const choose = async (editor, name, option) => {
      await trigger(editor, name).click();
      await page.getByRole('listbox', {name, exact: true})
        .getByRole('option', {name: option, exact: true}).click();
    };
    const reasoning = phone ? 'Bot reasoning' : 'Bot thinking';
    const high = phone ? 'High' : 'High · Unavailable';
    const renamed = `Reviewed bot ${width}`;
    let editor = await editBot(pinned.name);
    await editor.getByLabel('Name', {exact: true}).fill(renamed);
    await choose(editor, 'Bot agent', initial.agents[1].name);
    assert.equal((await trigger(editor, 'Bot model').textContent()).trim(), 'keep-model · offline-fixture · Unavailable');
    assert.equal((await trigger(editor, reasoning).textContent()).trim(), high);
    await screen(`bot-settings-${width}`);
    const commands = editor.getByRole(phone ? 'region' : 'radiogroup', {name: 'Run commands', exact: true});
    const ask = commands.getByRole(phone ? 'button' : 'radio', {name: 'Ask first', exact: true});
    await commands.scrollIntoViewIfNeeded();
    assert.equal(await ask.getAttribute(phone ? 'aria-pressed' : 'aria-checked'), 'true');
    await screen(`bot-settings-controls-${width}`);
    await trigger(editor, 'Save').click();
    await editor.waitFor({state: 'hidden'});
    const updated = await getBot();
    assert.deepEqual(updated, {...created.value, name: renamed, agent_id: initial.agents[1].id,
      revision: created.value.revision + 1});
    editor = await editBot(renamed);
    assert.equal(await editor.getByLabel('Instructions', {exact: true}).inputValue(), pinned.instructions);
    assert.equal((await trigger(editor, reasoning).textContent()).trim(), high);
    await choose(editor, reasoning, 'Model default');
    await trigger(editor, 'Save').click();
    await editor.waitFor({state: 'hidden'});
    assert.deepEqual(await getBot(), {...updated, thinking_variant: '', revision: updated.revision + 1});
    await openBots();
    await button('Create bot').click();
    const fresh = editorNamed('New bot');
    const nameField = fresh.getByLabel('Name', {exact: true});
    const instructions = fresh.getByLabel('Instructions', {exact: true});
    await nameField.fill(`New teammate ${width}`);
    if (!phone) {
      await nameField.press('Tab');
      assert(await instructions.evaluate(e => e === document.activeElement));
      await instructions.press('Shift+Tab');
      assert(await nameField.evaluate(e => e === document.activeElement));
    }
    await instructions.fill('Bot-local fixture instructions.');
    const create = phone
      ? trigger(fresh, 'Create bot')
      : trigger(fresh.locator('footer.sk-detail-foot'), 'Add');
    await create.click();
    await fresh.waitFor({state: 'hidden'});
    const roster = await listBots();
    const newcomer = roster.find(bot => bot.name === `New teammate ${width}`);
    assert.equal(newcomer.instructions, 'Bot-local fixture instructions.');
    evidence.push({width, beforeRevision: before.revision, competingRevision: winner.revision,
      migratedRevision: moved.revision, finalRevision: final.revision, saveRequestsOnConflict: saves,
      machineName: {rootPrefilled: true, renamed: final.machine_name, reloaded: true, invalidSaveDisabled: true, ownerNamePreserved: true},
      botSetup: {created: true, edited: true, pinsPreserved: true, reasoningChangedExplicitly: true, reloaded: true}});
  }
  assert.deepEqual(errors, []);
  const serverHash = createHash('sha256').update(await readFile(join(bundle, 'server'))).digest('hex');
  await writeFile(join(root, 'result.json'), JSON.stringify({passed: true, serverHash, evidence, errors}, null, 2));
  console.log(`PASS: root machine rename/reload, instruction migration, and bot setup at both widths. Evidence: ${root}`);
} catch (error) {
  if (page) {
    await screen('failure').catch(() => {});
    await writeFile(join(root, 'failure.html'), await page.content()).catch(() => {});
  }
  await writeFile(join(root, 'failure.txt'), String(error));
  console.error(`FAIL: ${root}`);
  throw error;
} finally {
  try {
    await browser?.close();
  } finally {
    await daemon?.stop();
  }
}
