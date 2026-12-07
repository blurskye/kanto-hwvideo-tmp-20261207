// Focus and SVG geometry regression in a disposable browser. This is not
// Android interaction acceptance. Build CSS with dx first.
// node scripts/tests/mobile-surface-styles.mjs PLAYWRIGHT_MODULE CHROME OUT [SHIPPING_CSS]
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {readFile, mkdir, writeFile} from 'node:fs/promises';
import {resolve} from 'node:path';

const [modulePath, executablePath, output, cssPath = 'frontends/graphical/shared/assets/tailwind.css'] = process.argv.slice(2);
assert(modulePath && executablePath && output);
const {chromium} = createRequire(import.meta.url)(resolve(modulePath));
const icons = await readFile('frontends/graphical/shared/src/components/shared/icons.rs', 'utf8');
const icon = icons.split('pub(crate) fn IconSettings() -> Element {')[1].split('\n}\n')[0];
const path = icon.match(/path \{ d: "([^"]+)"/)[1];
const paint = icons.match(/const OUTLINE_ICON_STYLE: &str = "([^"]+)"/)[1];
const css = await readFile(cssPath, 'utf8');
const browser = await chromium.launch({executablePath, headless: true, args: ['--no-sandbox']});
const evidence = [];
try {
  const page = await browser.newPage();
  await page.route('**/*', route => route.abort());
  for (const [theme, width] of [['dark', 393], ['dark', 1280], ['light', 393], ['light', 1280]]) {
    const palette = await readFile(`frontends/graphical/shared/src/features/appearance/${theme}.css`, 'utf8');
    await page.setViewportSize({width, height: 852});
    await page.setContent(`<style>${css}\n:root{${palette}}</style><div class="mobile-shell" data-drawer-active="true" style="--drawer-p:1;--drawer-w:260px"><aside class="mobile-drawer" tabindex="-1" aria-label="Navigation"><button aria-label="Settings"><svg style="${paint}" viewBox="0 0 24 24" width="20" height="20"><circle cx="12" cy="12" r="3"/><path d="${path}"/></svg></button><input aria-label="Search"/></aside></div>`);
    const bounds = await page.locator('svg').evaluate(svg => {
      const {x, y, width, height} = svg.getBBox();
      return {x, y, width, height, stroke: Number.parseFloat(getComputedStyle(svg).strokeWidth)};
    });
    assert(bounds.x - bounds.stroke / 2 >= 0, 'left stroke must fit');
    assert(bounds.y - bounds.stroke / 2 >= 0, 'top stroke must fit');
    assert(bounds.x + bounds.width + bounds.stroke / 2 <= 24, 'right stroke must fit');
    assert(bounds.y + bounds.height + bounds.stroke / 2 <= 24, 'bottom stroke must fit');
    assert.equal(bounds.x + bounds.width / 2, 12, 'cog centred horizontally');
    assert.equal(bounds.y + bounds.height / 2, 12, 'cog centred vertically');
    await page.locator('aside').focus();
    assert.equal(await page.locator('aside').evaluate(e => document.activeElement === e), true);
    assert.equal(await page.locator('aside').evaluate(e => getComputedStyle(e).outlineStyle), 'none', 'programmatic drawer anchor must not frame the app');
    await page.keyboard.press('Tab');
    assert.equal(await page.locator('button').evaluate(e => document.activeElement === e), true);
    assert.equal(await page.locator('button').evaluate(e => getComputedStyle(e).outlineStyle), 'solid', 'keyboard button focus preserved');
    await page.keyboard.press('Tab');
    assert.equal(await page.locator('input').evaluate(e => document.activeElement === e), true);
    assert.equal(await page.locator('input').evaluate(e => getComputedStyle(e).outlineStyle), 'solid', 'field focus preserved');
    const focus = await page.locator('input').evaluate(e => {
      const probe = document.createElement('span');
      probe.style.color = 'var(--kanto-text-primary)'; e.parentElement.append(probe);
      const expected = getComputedStyle(probe).color; probe.remove();
      return {actual: getComputedStyle(e).outlineColor, expected};
    });
    assert.equal(focus.actual, focus.expected, 'mobile keyboard focus is neutral, not blue');
    evidence.push({theme, width, bounds, drawerOutline: false, buttonFocus: true, inputFocus: true, focus});
  }
  await page.setViewportSize({width: 393, height: 852});
  for (const surface of ['mobile-shell', 'mobile-settings-shell', 'mobile-editor', 'mobile-sheet', 'desktop-fixture']) {
    await page.setContent(`<style>${css}</style><div class="${surface}"><div class="port" tabindex="0" style="height:100px;width:240px;overflow:auto"><div style="height:600px;width:400px">Scrollable content</div></div></div>`);
    const port = page.locator('.port');
    assert.equal(await port.evaluate(e => getComputedStyle(e).scrollbarWidth), surface === 'desktop-fixture' ? 'thin' : 'none');
    await port.hover();
    await page.mouse.wheel(0, 100);
    await page.waitForFunction(() => document.querySelector('.port').scrollTop > 0);
    const scrolled = await port.evaluate(e => e.scrollTop);
    await port.focus();
    await page.keyboard.press('ArrowDown');
    await page.waitForFunction(before => document.querySelector('.port').scrollTop > before, scrolled);
    evidence.push({surface, wheelScroll: true, keyboardScroll: true, scrollbar: surface === 'desktop-fixture' ? 'thin' : 'none'});
  }
  const controls = await readFile('frontends/graphical/shared/src/features/settings_controls.rs', 'utf8');
  const switchClasses = controls.match(/class: if enabled \{ "([^"]+)" \} else \{ "([^"]+)" \}/);
  assert(switchClasses, 'Use actual settings-switch classes');
  const touch = await browser.newContext({hasTouch: true, isMobile: true, viewport: {width: 393, height: 852}});
  const touchPage = await touch.newPage();
  await touchPage.route('**/*', route => route.abort());
  for (const theme of ['dark', 'light']) {
    const palette = await readFile(`frontends/graphical/shared/src/features/appearance/${theme}.css`, 'utf8');
    for (const surface of ['mobile-shell', 'mobile-settings-shell', 'mobile-agent-page', 'mobile-editor', 'mobile-sheet', 'desktop-fixture']) {
      await touchPage.setContent(`<style>${css}\n:root{${palette}}</style><div class="${surface}"><div class="search focus-within:ring-1 focus-within:ring-kanto-accent"><input class="kanto-field" aria-label="Name"/></div><input id="check" type="checkbox" checked/><span id="enabled" class="${switchClasses[1]}"></span><span id="disabled" class="${switchClasses[2]}"></span><button class="choice border border-kanto-accent" aria-pressed="true">Selected</button><a style="color:var(--kanto-link)">Link</a><span class="reference" style="color:var(--kanto-text-primary)"></span></div>`);
      await touchPage.getByRole('textbox').tap();
      const state = await touchPage.evaluate(() => {
        const style = selector => getComputedStyle(document.querySelector(selector));
        return {focus: style('input').outlineColor, border: style('input').borderTopColor,
          ring: style('.search').boxShadow, selected: style('.choice').borderTopColor,
          enabled: style('#enabled').backgroundColor, disabled: style('#disabled').backgroundColor, checkbox: style('#check').accentColor,
          knob: getComputedStyle(document.querySelector('#enabled'), '::after').backgroundColor,
          expected: style('.reference').color, tap: style('input').webkitTapHighlightColor, link: style('a').color};
      });
      if (surface === 'desktop-fixture') {
        assert.notEqual(state.focus, state.expected, 'desktop accent unchanged');
      } else {
        for (const key of ['focus', 'border', 'selected', 'enabled', 'checkbox']) assert.equal(state[key], state.expected, `${surface}: ${key} is neutral`);
        assert(state.ring.includes(state.expected), 'search focus ring is neutral');
        assert.equal(state.tap, 'rgba(0, 0, 0, 0)', 'no blue browser tap flash');
        assert.notEqual(state.enabled, state.disabled, 'enabled and disabled states remain distinct');
        const luminance = rgb => rgb.match(/[\d.]+/g).slice(0, 3).map(Number).map(n => n / 255).map(n => n <= .04045 ? n / 12.92 : ((n + .055) / 1.055) ** 2.4).reduce((sum, n, i) => sum + n * [.2126, .7152, .0722][i], 0);
        for (const track of [state.enabled, state.disabled]) {
          const a = luminance(track), b = luminance(state.knob);
          assert((Math.max(a, b) + .05) / (Math.min(a, b) + .05) >= 3, 'switch thumb remains discernible');
        }
        assert.notEqual(state.link, state.expected, 'links retain their separate semantic color');
      }
      evidence.push({theme, surface, state});
    }
  }
  await touch.close();
  await mkdir(output, {recursive: true});
  await writeFile(`${output}/surface-styles.json`, JSON.stringify(evidence, null, 2));
  console.log('PASS: centred, unclipped settings icon; no drawer frame; keyboard focus preserved; mobile bars hidden without disabling scrolling; desktop bars retained.');
} finally {
  await browser.close();
}
