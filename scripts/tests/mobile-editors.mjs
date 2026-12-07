// Real Rust editor/picker fixture in a disposable browser. No backend or inference.
// Args: PLAYWRIGHT_MODULE CHROME FIXTURE_DIRECTORY OUTPUT_DIRECTORY
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {createServer} from 'node:http';
import {createHash} from 'node:crypto';
import {readFile, mkdir, writeFile} from 'node:fs/promises';
import {resolve, join, extname} from 'node:path';
const [modulePath, executablePath, directory, output, stylesheet] = process.argv.slice(2);
const root = resolve(directory), out = resolve(output);
// DX scans package sources more narrowly than a workspace-wide Tailwind run.
// Exercise its exact shipping stylesheet, without recompiling the Rust fixture.
const css = await readFile(stylesheet ? resolve(stylesheet) : new URL('../../frontends/graphical/shared/assets/tailwind.css', import.meta.url), 'utf8');
const cssHash = createHash('sha256').update(css).digest('hex');
await mkdir(out, {recursive: true});
const server = createServer(async (req, res) => {
  try {
    const pathname = new URL(req.url, 'http://fixture').pathname;
    const path = join(root, pathname === '/' ? 'index.html' : pathname);
    assert(path.startsWith(root + '/'));
    const data = await readFile(path);
    res.setHeader('Content-Type', {'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.wasm':'application/wasm'}[extname(path)] || 'application/octet-stream');
    res.end(data);
  } catch { res.writeHead(404); res.end(); }
});
await new Promise(done => server.listen(0, '127.0.0.1', done));
const origin = `http://127.0.0.1:${server.address().port}`;
const {chromium} = createRequire(import.meta.url)(resolve(modulePath));
const browser = await chromium.launch({executablePath, headless: true});
const evidence = [], errors = [];
let lastPage;
try {
  for (const scale of [90, 100]) for (const theme of ['dark', 'light']) {
    const context = await browser.newContext({viewport:{width:393,height:852}, hasTouch:true, isMobile:true});
    await context.addInitScript(({scale, theme}) => localStorage.setItem('kanto.appearance', JSON.stringify({scale,theme,codeSize:12,motion:'on'})), {scale,theme});
    await context.route('**/*', route => new URL(route.request().url()).origin === origin ? route.continue() : route.abort());
    const page = await context.newPage();
    lastPage = page;
    page.on('pageerror', error => errors.push(String(error)));
    const cdp = await context.newCDPSession(page);
    // Official CDP safe-area override: real env() lengths, not replacement CSS.
    await cdp.send('Emulation.setSafeAreaInsetsOverride', {insets:{top:32,bottom:24,left:0,right:0}});
    await page.goto(origin + '/?editors');
    await page.evaluate(async () => { const fixture = await import('/fixture.js'); await fixture.default(); });
    await page.waitForFunction(scale => Math.abs(Number(getComputedStyle(document.querySelector('#main')).zoom) - scale/100) < .001, scale);
    await page.locator('.mobile-picker-trigger').waitFor();
    await page.evaluate(css => {
      const style = [...document.querySelectorAll('style')].find(e => e.textContent.startsWith('/*! tailwindcss'));
      if (!style) throw Error('Missing real fixture stylesheet');
      style.textContent = css;
      style.dataset.editorFixtureCss = 'shipping';
    }, css);
    const button = name => page.getByRole('button', {name,exact:true});
    const screenshot = name => page.screenshot({path:join(out,`${theme}-${scale}-${name}.png`)});
    const bounds = async locator => {
      const r = await locator.boundingBox(); assert(r, 'Control must be rendered');
      const height = page.viewportSize().height;
      assert(r.x >= -1 && r.x+r.width <= 394, `Horizontal clipping: ${JSON.stringify(r)}`);
      assert(r.y >= 31 && r.y+r.height <= height-23, `Unsafe area/keyboard overlap: ${JSON.stringify(r)} in ${height}`);
      const hit = await locator.evaluate(e => { const r=e.getBoundingClientRect(); return e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)); });
      assert(hit, 'Control must receive touches, not merely be visible');
      return r;
    };
    const openPicker = async (trigger, label) => {
      // Hydration starts with the SSR desktop fallback until viewport measurement.
      await trigger.and(page.locator('[aria-haspopup="dialog"]')).waitFor();
      await trigger.tap();
      const picker = page.getByRole('dialog', {name:`${label} picker`,exact:true});
      await picker.waitFor();
      await picker.getByRole('button', {name: `Close ${label} picker`, exact: true})
        .and(page.locator(':focus')).waitFor();
      assert.equal(await page.evaluate(() => ['INPUT','TEXTAREA'].includes(document.activeElement?.tagName)), false, 'Opening must not focus Search/open the keyboard');
      await bounds(picker);
      assert.equal(await picker.locator('[role="option"]').count(), 36);
      return picker;
    };
    const filter = async (picker, query) => {
      await picker.getByRole('searchbox').fill(query);
      await page.waitForFunction(() => document.querySelectorAll('.mobile-picker-option').length === 1);
    };
    let picker = await openPicker(button('Model'), 'Model');
    await screenshot('settings-picker');
    await filter(picker, 'model 24');
    await page.setViewportSize({width:393,height:460});
    await page.waitForTimeout(300);
    const result = picker.getByRole('option');
    assert.equal(await result.count(), 1);
    await bounds(result);
    await screenshot('keyboard-picker');
    await result.tap();
    await picker.waitFor({state:'hidden'});
    assert.equal(await page.locator('#choice').textContent(), 'model-24');
    await page.setViewportSize({width:393,height:852});
    await page.waitForTimeout(300);
    picker = await openPicker(button('Model'), 'Model');
    await page.keyboard.press('Escape');
    await picker.waitFor({state:'hidden'});
    assert.equal(await page.locator('#choice').textContent(), 'model-24', 'Dismissal must not select anything');
    assert(await button('Model').evaluate(e => e === document.activeElement), 'Restore trigger focus');

    await button('Open bot').tap();
    const bot = page.getByRole('dialog',{name:'New bot',exact:true});
    await bot.waitFor();
    await bounds(bot.getByRole('button',{name:'Create bot',exact:true}));
    await bounds(bot.getByRole('button',{name:'Close',exact:true}));
    assert.equal(await bot.getByText(/^Selection:/).count(), 0);
    await screenshot('bot-header');
    await bot.getByLabel('Name',{exact:true}).fill('Retained bot draft');
    picker = await openPicker(bot.getByRole('button',{name:'Bot model',exact:true}), 'Bot model');
    await filter(picker, 'model 19');
    await page.setViewportSize({width:393,height:460}); await page.waitForTimeout(300);
    await bounds(picker.getByRole('option'));
    await picker.getByRole('option').tap();
    await picker.waitFor({state:'hidden'});
    await page.setViewportSize({width:393,height:852}); await page.waitForTimeout(300);
    assert.match(await bot.getByRole('button',{name:'Bot model',exact:true}).textContent(), /Fixture model 19/);
    assert.equal(await bot.getByLabel('Name',{exact:true}).inputValue(), 'Retained bot draft');
    assert.equal(await bot.getByLabel('Standing instructions',{exact:true}).inputValue(), 'Keep bot instructions');
    await bounds(bot.getByRole('button',{name:'Create bot',exact:true}));
    await bot.getByRole('button',{name:'Close',exact:true}).tap();

    await button('Open agents').tap();
    const agent = page.getByRole('dialog',{name:'Agents',exact:true});
    await agent.getByRole('button',{name:/Fixture agent.*Disposable/}).tap();
    const save = agent.locator('.detail-view.active').getByRole('button',{name:'Save configuration',exact:true});
    await save.waitFor();
    await bounds(save);
    assert.equal(await save.count(), 1, 'Exactly one safely positioned action row');
    const main = agent.locator('.agent-role').filter({hasText:'Main agent'});
    const sub = agent.locator('.agent-role').filter({hasText:'Subagent'});
    assert.equal(await main.getAttribute('aria-pressed'), 'true');
    assert.match(await main.textContent(), /Enabled/);
    await main.tap();
    assert.equal(await main.getAttribute('aria-pressed'), 'false');
    assert.match(await main.textContent(), /Disabled/);
    assert.equal(await sub.getAttribute('aria-pressed'), 'true', 'Roles are independent');
    await sub.tap();
    await button('Disable anyway').tap();
    assert.equal(await sub.getAttribute('aria-pressed'), 'false');
    assert.match(await sub.textContent(), /Disabled/);
    await screenshot('roles-disabled');
    await main.tap(); await sub.tap();
    assert.equal(await main.getAttribute('aria-pressed'), 'true');
    assert.equal(await sub.getAttribute('aria-pressed'), 'true');
    await screenshot('roles-enabled');
    picker = await openPicker(agent.getByRole('button',{name:'Subagent model',exact:true}), 'Subagent model');
    await filter(picker, 'model 31');
    await page.setViewportSize({width:393,height:460}); await page.waitForTimeout(300);
    await bounds(picker.getByRole('option'));
    await picker.getByRole('option').tap();
    await picker.waitFor({state:'hidden'});
    assert.match(await agent.getByRole('button',{name:'Subagent model',exact:true}).textContent(), /Fixture model 31/);
    await bounds(save);
    assert(await agent.locator('.list-view.behind').evaluate(e => e.inert), 'Picker dismissal must preserve inactive-page isolation');
    await screenshot('agent-model-keyboard');
    await page.setViewportSize({width:393,height:852}); await page.waitForTimeout(300);
    await agent.getByRole('button',{name:'Back to agents',exact:true}).tap();
    await agent.locator('.list-view.active').waitFor();
    await bounds(agent.locator('.list-view.active').getByRole('button',{name:'Save configuration',exact:true}));
    assert(await agent.locator('.list-view.active').getByText('Unsaved changes',{exact:true}).isVisible(), 'List retains configuration actions and dirty-state visibility');
    await agent.locator('.mobile-agent-card-main').first().tap();
    picker = await openPicker(agent.getByRole('button',{name:'Subagent model',exact:true}), 'Subagent model');
    await page.keyboard.press('F2'); // Fixture navigation unmounts the actual caller.
    await picker.waitFor({state:'hidden'});
    await agent.waitFor({state:'hidden'});
    await button('Open bot').tap();
    await bot.waitFor();
    assert.equal(await bot.getByLabel('Name',{exact:true}).inputValue(), 'Retained bot draft');
    await bot.getByRole('button',{name:'Close',exact:true}).tap();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
    assert.equal(await page.locator('style[data-editor-fixture-css="shipping"]').textContent(), css, 'The shipping stylesheet stays in use through interaction');
    evidence.push({theme,scale,safeTop:32,safeBottom:24,keyboardHeight:460,settingsSelection:true,botDraftPreserved:true,independentRoles:true,agentSelection:true,actionsHitTested:true});
    await context.close();
  }
  assert.deepEqual(errors, []);
  await writeFile(join(out,'result.json'), JSON.stringify({passed:true,cssHash,evidence,errors},null,2));
  console.log('PASS: real Rust pickers/editors; 90/100%; both themes; safe-area hit testing, keyboard-sized viewports, selection, drafts and independent explicit roles.');
} catch (error) {
  if (lastPage && !lastPage.isClosed()) {
    await lastPage.screenshot({path:join(out,'failure.png')});
    await writeFile(join(out,'failure.html'), await lastPage.content());
    await writeFile(join(out,'failure.json'), JSON.stringify({error:String(error),errors,viewport:await lastPage.evaluate(() => ({width:innerWidth,height:innerHeight,focus:document.activeElement?.outerHTML?.slice(0,300)}))},null,2));
  }
  throw error;
} finally { await browser.close(); await new Promise(done => server.close(done)); }
