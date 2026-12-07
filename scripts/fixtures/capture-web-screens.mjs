// Owned capture data and Playwright automation, never shipped with the app.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {renameSync} from 'node:fs';
import {readFile, writeFile, unlink, mkdir, rename} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {createHash} from 'node:crypto';
import {createServer} from 'node:http';
import {describeRow, seedSidebarMatrix, verifyBotStatus, verifyStatus} from './sidebar-status.mjs';

const SCREEN_TIMEOUT_MS = 60000;
const SCREEN_CLEANUP_MS = 5000;
const DISCARD_GROUP_EXIT = 2;

class CaptureGroupError extends Error {}
// A screen this machine can't show for real (say, no supervised terminal). It
// is reported as skipped, with its reason, and never faked.
class ScreenSkipped extends Error {}
const noSupervision = process.env.KANTO_CAPTURE_NO_SUPERVISION;

function deadline(task, timeoutMs, onTimeout) {
  let timer;
  return Promise.race([
    task,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(onTimeout()), timeoutMs);
    }),
  ]).finally(() => clearTimeout(timer));
}

// A BrowserServer close includes both Chromium exit and Playwright's pipe and
// profile cleanup. Close the automation connection before stopping the server.
export async function shutdownBrowser(server, browser, {
  disconnectMs = 2000, graceMs = 10000, reapMs = 3000, log = console.error,
} = {}) {
  const child = server.process();
  const contexts = browser?.contexts() ?? [];
  const pages = contexts.reduce((count, context) => count + context.pages().length, 0);
  const scope = `Chromium PID ${child.pid}, ${contexts.length} contexts, ${pages} pages`;
  if (browser?.isConnected()) {
    try {
      await deadline(browser.close(), disconnectMs, () => new Error("Couldn't disconnect Playwright."));
    } catch (error) {
      log(`Capture cleanup (${scope}): ${error.message.split('\n')[0]}`);
    }
  }
  const closing = server.close();
  const timedOut = () => new Error("Couldn't close the browser.");
  try {
    await deadline(closing, graceMs, timedOut);
  } catch {
    const exited = () => child.exitCode !== null || child.signalCode !== null;
    if (!exited()) {
      const exit = new Promise(resolve => child.once('exit', resolve));
      if (child.kill('SIGKILL')) log(`Capture cleanup (${scope}): sent SIGKILL after graceful shutdown failed.`);
      await deadline(exit, reapMs, timedOut);
    } else {
      log(`Capture cleanup (${scope}): Chromium exited; closing its remaining Playwright pipes.`);
    }
    // ChildProcess 'close' also waits for pipe EOF, unlike 'exit'. No browser
    // process is left to talk to; release these ends if a descendant held one.
    for (const pipe of child.stdio) pipe?.destroy();
    await deadline(closing, reapMs, timedOut);
  }
}

// The timer also covers Playwright operations without built-in timeouts, such
// as page evaluation and context teardown. A timed-out job owns no next page.
export async function captureEach(screens, capture, failed, timeoutMs = SCREEN_TIMEOUT_MS,
  cleanupMs = SCREEN_CLEANUP_MS) {
  for (const screen of screens) {
    const controller = new AbortController();
    const task = Promise.resolve().then(() => capture(screen, controller.signal));
    try {
      await deadline(task, timeoutMs, () => {
        const error = new Error(`Couldn't capture within ${timeoutMs / 1000}s.`);
        error.name = 'ScreenTimeout';
        controller.abort(error);
        return error;
      });
    } catch (error) {
      if (controller.signal.aborted) {
        // Cancellation can interrupt fixture restoration too. Even if the task
        // settles during cleanup, do not give its daemon to another scene.
        const unsettled = await deadline(task.then(() => false, () => false), cleanupMs, () => error)
          .catch(() => true);
        await failed(screen, controller.signal.reason);
        throw new CaptureGroupError(unsettled ? 'Screen did not finish cleanup.' : 'Screen timed out.', {cause: error});
      }
      await failed(screen, error);
    }
  }
}

const [modulePath, executablePath, origin, state, output, selected] = process.argv.slice(2);
if (modulePath) await main();

async function main() {
  const screens = JSON.parse(selected);
  const failures = [];
  const failedScreens = new Set();
  let discardGroup = false;
  let holdReview = false;
  let activityReview = false;
  const sidebarPrompt = 'Wait in the sidebar status capture.';
  let releaseBarWorker;
  let failRetryTurn = true;
  let retryFailureGate = Promise.resolve();
  const captureActivity = screens.some(screen => screen.activity || screen.name.startsWith('d02-chat-tools'));
  const captureScript = screens.every(screen => screen.codemodeScript);
  const scriptPrompt = 'Review these totals.';
  const scriptAnswer = 'The script calculated 54.';
  const modelId = 'ridge-14b';
  const modelName = 'Ridge 14B';
  const providerName = 'Northstar AI';
  const projectTitle = 'Research lab';
  const projectSlug = 'research-lab';
  const projectFolder = `${state}/home/code/${projectSlug}`;
  const displayProjectFolder = `/home/morgan/code/${projectSlug}`;
  const sampleFile = 'sample_windows.py';
  const sampleLines = [
    '"""Group observations into complete review windows."""',
    '',
    'def complete_windows(samples, size=4):',
    '    if size < 1:',
    '        raise ValueError("Window size must be positive")',
    '',
    '    for start in range(0, len(samples) - size + 1, size):',
    '        window = samples[start : start + size]',
    '        yield sum(window) / len(window)',
    '',
    'averages = list(complete_windows([6, 7, 8, 9, 4, 5, 6, 7]))',
    'print(averages)',
  ];
  const answerText = 'The review is finished.';
  let closing, browser;
  const newSession = () => ({
    step: 'open browser context', pageErrors: [], consoleErrors: [], responses: [],
  });
  const setup = newSession();
  const closeContext = session => {
    if (!session.context) return;
    return session.closed ??= session.context.close();
  };
  const model = createServer(async (req, res) => {
    try {
      if (req.url === '/favicon.ico') {
        res.writeHead(204);
        return res.end();
      }
      if (req.url === '/page') {
        res.writeHead(200, {'Content-Type': 'text/html'});
        return res.end(await readFile(new URL('./capture-page.html', import.meta.url)));
      }
      if (req.url === '/scroll' || req.url.startsWith('/scroll?')) {
        res.writeHead(200, {'Content-Type': 'text/html'});
        return res.end(await readFile(new URL('./scroll-stripes.html', import.meta.url)));
      }
      assert.equal(req.headers.authorization, 'Bearer capture-only');
      if (req.method === 'GET' && req.url === '/models') {
        res.writeHead(200, {'Content-Type': 'application/json'});
        return res.end(JSON.stringify({data: [{id: modelId, name: modelName,
          limit: {context: 100000, output: 1000}, modalities: {input: ['text'], output: ['text']}, reasoning: false}]}));
      }
      assert.equal(req.url, '/chat/completions');
      let raw = '';
      for await (const chunk of req) { raw += chunk; assert(raw.length < 4 * 1024 * 1024); }
      const body = JSON.parse(raw);
      assert.equal(body.model, modelId);
      // The turn's user text: the sent prompt plus any prompt-stack reminder the
      // runtime injects after it as another user message.
      const lastOther = body.messages.findLastIndex(m => m.role !== 'user');
      const prompt = JSON.stringify(body.messages.slice(lastOther + 1).map(m => m.content));
      const mention = prompt.includes('to check it.') || prompt.includes('Explain this part of');
      if (mention) {
        assert(prompt.includes('[`research/pipeline.py`#L12-20]') && prompt.includes('**`@Reviewer`**'),
          'the latest sent draft must contain both expanded mentions: ' + prompt.slice(-800));
      }
      if (body.stream && failRetryTurn && body.messages.some(m =>
        m.role === 'user' && JSON.stringify(m.content).includes('Test a failed turn.'))) {
        await retryFailureGate;
        res.writeHead(400, {'Content-Type': 'application/json'});
        return res.end(JSON.stringify({error: {message: 'Capture provider refusal'}}));
      }
      const child = body.messages.some(m => m.role === 'user' && JSON.stringify(m.content).includes('Read the project notes'));
      const waiting = body.stream && body.messages.some(m => m.role === 'user' && JSON.stringify(m.content).includes('Wait for the review.'));
      const hasResult = body.messages.some(m => m.role === 'tool');
      const notice = body.stream && body.messages
        .filter(m => m.role === 'user')
        .map(m => JSON.stringify(m.content).match(/Capture run notice: (failed|retry|limit)/))
        .find(Boolean);
      if (notice) {
        const [, kind] = notice;
        const [status, code] = kind === 'failed' ? [400, 'bad_request'] :
          kind === 'retry' ? [429, 'rate_limit_exceeded'] : [429, 'insufficient_quota'];
        res.writeHead(status, {'Content-Type': 'application/json', 'Retry-After': kind === 'retry' ? '12' : '180'});
        return res.end(JSON.stringify({error: {code, type: code, message: 'Capture only'}}));
      }
      if ((body.stream && prompt.includes(sidebarPrompt)) ||
        (waiting && (holdReview || (activityReview && hasResult)))) {
        res.writeHead(200, {'Content-Type': 'text/event-stream'});
        res.write(': waiting\n\n');
        return;
      }
      const barTask = body.messages.find(m => m.role === 'user' && typeof m.content !== 'undefined'
        && JSON.stringify(m.content).includes('Capture worker:'));
      if (body.stream && barTask && !JSON.stringify(barTask.content).includes('Capture worker: summarize')) {
        res.writeHead(200, {'Content-Type': 'text/event-stream'});
        res.write(': worker still running\n\n');
        const release = () => {
          const chunks = [
            {delta: {content: 'The comparison is ready.'}, finish_reason: null},
            {delta: {}, finish_reason: 'stop'},
          ];
          for (const chunk of chunks) res.write(`data: ${JSON.stringify({choices: [{index: 0, ...chunk}]})}\n\n`);
          res.end('data: [DONE]\n\n');
        };
        releaseBarWorker = release;
        res.on('close', () => { if (releaseBarWorker === release) releaseBarWorker = undefined; });
        return;
      }
      const barParent = body.messages.find(m => m.role === 'user' && JSON.stringify(m.content).includes('Set up the subagent bar.'));
      let delta, finish = 'stop';
      const questionPrompt = body.messages.find(m => m.role === 'user' && JSON.stringify(m.content).includes('Ask how to record the results.'));
      if (body.stream && questionPrompt && !hasResult && body.tools?.some(t => t.function.name === 'ask_user')) {
        finish = 'tool_calls';
        const questions = [
          {question: 'Two windows are just under the minimum. What should happen to them?', options: [
            {label: 'Mark them provisional', description: 'Keep both windows out of the final count.'}, {label: 'Drop them'}, {label: 'Keep them as final'}]},
          {question: 'Where should the rule be noted?', options: [
            {label: 'research/NOTES.md'}, {label: 'README.md'}]},
        ];
        if (JSON.stringify(questionPrompt.content).includes('sample')) questions.splice(0, 2,
          {question: 'Which sample should the regression check use?', options: [{label: 'The 2025 holdout'}, {label: 'A fresh 2026 split'}]});
        delta = {tool_calls: [{index: 0, id: 'capture-question', type: 'function', function: {
          name: 'ask_user', arguments: JSON.stringify({questions}),
        }}]};
      } else if (waiting && activityReview && body.tools?.some(t => t.function.name === 'file_read')) {
        finish = 'tool_calls';
        delta = {tool_calls: [{index: 0, id: 'capture-live-read', type: 'function', function: {
          name: 'file_read', arguments: JSON.stringify({path: 'notes.txt'}),
        }}]};
      } else if (body.stream && captureScript) {
        assert(body.messages.some(m => m.role === 'user' && JSON.stringify(m.content).includes(scriptPrompt)),
          'the script scenario must send its arithmetic prompt');
        const result = body.messages.find(m => m.role === 'tool' && m.tool_call_id === 'total-the-results');
        if (result) {
          const output = JSON.stringify(result.content);
          assert.match(output, /\b54\b/, `the runtime returned the script total: ${output.slice(0, 400)}`);
          delta = {content: scriptAnswer};
        } else {
          assert(!hasResult, 'do not confuse other tool results with the script result');
          assert(body.tools?.some(t => t.function.name === 'exec'), 'script review needs exec');
          finish = 'tool_calls';
          delta = {tool_calls: [{index: 0, id: 'total-the-results', type: 'function', function: {
            name: 'exec', arguments: JSON.stringify({code: '[12, 18, 24].reduce((total, count) => total + count, 0)'}),
          }}]};
        }
      } else if (mention) {
        delta = {content: 'I got both mentions.'};
      } else if (body.stream && prompt.includes('Confirm queued citations.')) {
        delta = {content: 'Queued citations checked.'};
      } else if (body.stream && prompt.includes('Summarize the queued comparison.')) {
        delta = {content: 'Queued comparison summarized.'};
      } else if (body.stream && barTask) {
        delta = {content: 'The summary is ready.'};
      } else if (body.stream && barParent) {
        const mixed = JSON.stringify(barParent.content).includes('Three workers.');
        const queue = JSON.stringify(barParent.content).includes('Keep the main run active.');
        const assignments = mixed ? ['summarize the notes', 'compare the sources', 'check the evidence'] : ['compare the sources'];
        if (!hasResult) {
          finish = 'tool_calls';
          delta = {tool_calls: assignments.map((assignment, index) => ({
            index, id: `capture-bar-${index}`, type: 'function', function: {
              name: 'subagent_start', arguments: JSON.stringify({
                agent_id: mixed ? ['capture-worker', 'capture-worker-2', 'capture-worker-3'][index] : 'capture-worker',
                task: `Capture worker: ${assignment}.`, background: !queue,
              }),
            },
          }))};
        } else {
          delta = {content: 'The workers are reviewing the notes.'};
        }
      } else if (!child && !hasResult && body.tools?.some(t => t.function.name === 'subagent_start')) {
        finish = 'tool_calls';
        delta = {tool_calls: [{index: 0, id: 'capture-delegate', type: 'function', function: {
          name: 'subagent_start', arguments: JSON.stringify({agent_id: 'research-reviewer', task: 'Read the project notes and give a short summary.'}),
        }}]};
        if (captureActivity && body.tools.some(t => t.function.name === 'file_read')) {
          for (const [index, name] of ['notes.txt', 'missing.txt'].entries()) {
            delta.tool_calls.push({index: index + 1, id: `capture-read-${index}`, type: 'function',
              function: {name: 'file_read', arguments: JSON.stringify({path: name})}});
          }
        }
      } else delta = {content: child ? 'The project notes are ready.' : 'The review is finished.'};
      // Connection validation also makes a non-streaming request.
      if (!body.stream) {
        res.writeHead(200, {'Content-Type': 'application/json'});
        return res.end(JSON.stringify({id: 'capture-check', object: 'chat.completion', model: modelId,
          choices: [{index: 0, message: {role: 'assistant', content: 'Ready'}, finish_reason: 'stop'}]}));
      }
      res.writeHead(200, {'Content-Type': 'text/event-stream'});
      res.end(`data: ${JSON.stringify({choices: [{index: 0, delta, finish_reason: null}]})}\n\ndata: ${JSON.stringify({choices: [{index: 0, delta: {}, finish_reason: finish}]})}\n\ndata: [DONE]\n\n`);
    } catch (error) {
      console.error('Capture provider:', error.stack ?? String(error));
      res.writeHead(500); res.end(String(error));
    }
  });
  let stopRequested = false;
  let browserReady = false;
  function stop() {
    stopRequested = true;
    if (browserReady) {
      void closeBrowser().catch(error => console.error(error.message)).finally(() => process.exit(1));
    }
  }
  for (const signal of ['SIGTERM', 'SIGINT']) process.on(signal, stop);
  await new Promise(resolve => model.listen(0, '127.0.0.1', resolve));
  if (stopRequested) process.exit(1);
  const local = `http://127.0.0.1:${model.address().port}`;
  assert(![8192, 9333].includes(model.address().port));
  const {chromium} = createRequire(import.meta.url)(modulePath);
  const server = await chromium.launchServer({executablePath, headless: true, timeout: 30000,
    handleSIGTERM: false, handleSIGINT: false, handleSIGHUP: false});
  const pidFile = `${state}/capture-browser.pid`;
  const pid = server.process().pid;
  const stat = await readFile(`/proc/${pid}/stat`, 'utf8');
  // Field 22 is the start time; pair it with the PID for Python's emergency cleanup.
  await writeFile(pidFile, `${pid} ${stat.slice(stat.lastIndexOf(')') + 2).split(' ')[19]}\n`);
  function closeBrowser() {
    return closing ??= (async () => {
      await shutdownBrowser(server, browser);
      await unlink(pidFile).catch(error => { if (error.code !== 'ENOENT') throw error; });
    })();
  }
  browserReady = true;
  if (stopRequested) {
    stop();
    return;
  }
  let headers, cookies, config, account, project, bot, pool, chat, emptyChat, looseChat;
  function pageActions(session, screen, page, context, signal) {
    const role = (kind, name) => page.getByRole(kind, {name, exact: true});
    const button = name => role('button', name);
    const heading = (name, level = 1) => page.getByRole('heading', {name, level, exact: true});
    // A failed action speaks once: a toast on a wide window, the top banner on a phone.
    const notice = text => page.locator(screen.layout === 'phone' ? '.kanto-notice-banner' : '.kanto-toast').filter({hasText: text});
    async function act(description, action) {
      signal?.throwIfAborted();
      session.step = description;
      return await action();
    }
    async function reportSend() {
      try {
        const dom = await page.evaluate(() => {
          const visible = element => !element.closest('[hidden], [inert]') && element.getClientRects().length;
          const all = selector => [...document.querySelectorAll(selector)].filter(visible);
          const control = element => ({
            text: element.innerText.trim().slice(0, 180),
            label: element.getAttribute('aria-label'),
            title: element.title || undefined,
            disabled: element.matches(':disabled, [aria-disabled="true"]'),
          });
          return {
            editors: [...document.querySelectorAll('textarea[aria-label="Message Kanto Bot"]')].map(field => ({
              value: field.value.slice(0, 1000), readonly: field.readOnly,
              busy: field.closest('[aria-busy]')?.getAttribute('aria-busy'),
              inert: field.closest('[inert]')?.getAttribute('inert'),
              hidden: !!field.closest('[hidden]'), focused: field === document.activeElement,
            })),
            send: all('button.composer-send, button.mobile-send-btn').map(control),
            project: all('.composer-checkout button, button[aria-label="Choose project"], .place-trigger, button[aria-label="Choose access scope"]').map(control),
            attachments: all('.composer-attachment-strip:not(.message-attachment-strip)').map(control),
            notices: all('.kanto-toast, .kanto-notice-banner, [role="alert"]').map(control),
          };
        });
        console.error('Capture send:', screen.name, JSON.stringify({dom, responses: session.responses}));
      } catch {
        console.error("Couldn't read the composer diagnostics.");
      }
    }
    const click = locator => act(`click ${locator}`, async () => {
      try {
        await locator.click();
      } catch (error) {
        if (error.name === 'TimeoutError' && locator.toString() === button('Send message').toString()) await reportSend();
        throw error;
      }
    });
    // A wait that times out logs what the page showed instead, for the next round.
    const ready = locator => act(`ready ${locator}`, async () => {
      try {
        await locator.waitFor({state: 'visible'});
      } catch (error) {
        if (error.name === 'TimeoutError') {
          const shown = await page.evaluate(() => {
            const label = el => `${el.getAttribute('role') ?? el.tagName.toLowerCase()}:${el.getAttribute('aria-label') ?? ''}`
              + (el.closest('[inert]') ? ' inert' : '') + (el.closest('[aria-hidden="true"]') ? ' aria-hidden' : '')
              + (el.getClientRects().length ? '' : ' unboxed');
            return {
              url: location.pathname + location.search,
              surfaces: [...document.querySelectorAll('[role=region], [role=dialog], [role=menu], [role=listbox]')].map(label).slice(0, 30),
              headings: [...document.querySelectorAll('h1, h2')].filter(el => el.getClientRects().length).map(el => el.textContent.trim()).slice(0, 12),
              notes: [...document.querySelectorAll('[role=alert], [role=status], .kanto-toast, .kanto-notice-banner')].filter(el => el.getClientRects().length)
                .map(el => (el.getAttribute('aria-label') ?? '') + ' ' + el.textContent.trim().slice(0, 120)).slice(0, 10),
            };
          }).catch(String);
          console.error(`Capture wait: ${screen.name}: ${JSON.stringify(shown)}`);
        }
        throw error;
      }
    });
    async function dismissQuestion() {
      await click(page.getByRole('group', {name: / asks$/}).getByRole('button', {name: 'Dismiss', exact: true}));
      await ready(page.locator('.asked-row[data-outcome=dismissed]').getByText('Dismissed', {exact: true}));
      await ready(role('textbox', 'Message Kanto Bot'));
    }
    const goto = async path => {
      // SSR starts with System; the saved device preference proves client startup
      // finished before a click can be lost against server-only markup.
      await context.clearCookies({name: 'kanto.theme'});
      await act(`open ${path}`, () => page.goto(`${origin}${path}`, {waitUntil: 'domcontentloaded'}));
      if (headers) await act('ready saved appearance', () => page.locator(
        `#kanto-appearance-policy[data-theme-preference="${screen.light ? 'light' : 'dark'}"]`
      ).waitFor({state: 'attached'}));
    };
    async function ok(path, data = {}, bound = true) {
      return await act(`API ${path}`, async () => {
        const reply = await context.request.post(`${origin}${path}`, {headers: bound ? headers : {origin}, data, timeout: 15000});
        assert.equal(reply.status(), 200, `${path}: ${await reply.text()}`);
        return await reply.json();
      });
    }
    async function app() {
      await goto('/');
      await ready(button(screen.layout === 'phone' ? 'Open navigation' : 'Settings'));
    }
    async function openChat(id, phone) {
      await app();
      if (phone) await click(button('Open navigation'));
      // A chat sits under its project, or in Chats when it has none. Membership
      // attributes disambiguate identical titles, Show all reaches chats past the
      // first few, and a cold list offers its real recovery action if an initial
      // page was refused.
      // Inactive sidebar panels stay laid out beside the active one but are inert.
      const live = ':not([inert], [inert] *)';
      const row = page.locator(`.chat-link[data-chat-id="${id}"]${live}:visible`).first();
      const retry = page.getByRole('button', {name: 'Retry loading chats', exact: true}).and(page.locator(live)).locator('visible=true').first();
      const more = page.getByRole('button', {name: /^Show all/}).and(page.locator(live)).locator('visible=true').first();
      for (const tab of ['Projects', 'Chats']) {
        await click(role('tab', tab));
        const deadline = Date.now() + 15000;
        while (Date.now() < deadline && !await row.isVisible()) {
          if (await retry.isVisible()) await click(retry);
          else if (await more.isVisible()) await click(more);
          else await page.waitForTimeout(100);
        }
        if (await row.isVisible()) break;
      }
      await click(row);
      await ready(role('textbox', 'Message Kanto Bot').and(
        page.locator('[aria-busy="false"] textarea:not([readonly], [inert] *)')));
    }
    async function surface(tool, phone) {
      await click(button(phone ? 'Open tools' : 'Show side panel'));
      await ready(heading('New tab', 2));
      if (tool) await click(role('group', 'New tab').getByRole('button', {name: phone ? tool : `${tool} ${tool[0]}`, exact: true}));
    }
    async function browserPane(phone, visit = true) {
      await app();
      await surface('Browser', phone);
      const address = role('textbox', 'Search or enter address');
      await ready(address);
      if (!visit) return;
      const url = `${local}/page`;
      await act('fill Browser address', () => address.fill(url));
      await act('submit Browser address', () => address.press('Enter'));
      await ready(page.getByLabel('Browser page', {exact: true}));
      const requested = performance.now();
      const painted = () => act('ready Browser page: painted at the pane size', () => page.waitForFunction(({url, phone}) => {
        const address = document.querySelector('input[aria-label="Search or enter address"], input[aria-label="Address"]');
        const surface = document.querySelector('[aria-label="Browser page"]');
        const picture = [...(surface?.querySelectorAll('canvas:not(.kanto-browser-video-waiting), img') ?? [])]
          .find(node => node.getBoundingClientRect().width > 0 && getComputedStyle(node).visibility === 'visible');
        if (address?.value !== url || surface?.getAttribute('aria-busy') !== 'false' || !picture) return false;
        const width = picture.naturalWidth ?? picture.width;
        const height = picture.naturalHeight ?? picture.height;
        if (!width || !height) return false;
        if (phone) return true;
        const bounds = surface.getBoundingClientRect();
        const placed = picture.getBoundingClientRect();
        const fit = Math.min(bounds.width / width, bounds.height / height);
        // Correct proportions alone can still leave the old 1280×800 frame
        // letterboxed. Wait for the real page to reflow to the requested pane.
        if (Math.abs(width * fit - bounds.width) > 3 || Math.abs(height * fit - bounds.height) > 3) return false;
        const style = getComputedStyle(picture);
        const fits = picture instanceof HTMLImageElement
          ? style.objectFit === 'contain' && style.objectPosition === '50% 50%'
            && Math.abs(placed.width - bounds.width) <= 3 && Math.abs(placed.height - bounds.height) <= 3
          : Math.abs(placed.width - width * fit) <= 3 && Math.abs(placed.height - height * fit) <= 3;
        if (!fits || Math.abs((placed.left + placed.right - bounds.left - bounds.right) / 2) > 3
            || Math.abs((placed.top + placed.bottom - bounds.top - bounds.bottom) / 2) > 3) return false;
        // A resized blank frame isn't a painted page. Check the fixture's
        // light background and dark text in their separate, expected regions.
        // Video decoders can expose limited-range luma (#fafafa becomes ~231).
        const canvas = document.createElement('canvas');
        canvas.width = Math.min(width, 280);
        canvas.height = Math.min(height, 168);
        const context = canvas.getContext('2d');
        context.drawImage(picture, width >> 1, height >> 1, 1, 1, 0, 0, 1, 1);
        const [red, green, blue, alpha] = context.getImageData(0, 0, 1, 1).data;
        if (alpha !== 255 || red < 226 || Math.max(red, green, blue) - Math.min(red, green, blue) > 6) {
          return false;
        }
        context.drawImage(picture, 0, 0, canvas.width, canvas.height, 0, 0, canvas.width, canvas.height);
        const text = context.getImageData(18, 18, canvas.width - 18, canvas.height - 18).data;
        let ink = 0;
        for (let i = 0; i < text.length; i += 4) {
          if (text[i + 3] === 255 && Math.max(text[i], text[i + 1], text[i + 2]) <= red - 80 && ++ink >= 40) {
            return {width, height, pane: bounds.toJSON(), source: picture.tagName,
              frameLuma: red, paneBackground: getComputedStyle(surface).backgroundColor};
          }
        }
        return false;
      }, {url, phone}, {timeout: 28000}));
      try {
        const handle = await painted();
        const details = await handle.jsonValue();
        await handle.dispose();
        if (!phone) console.log('Browser first pane-size paint:', screen.name,
          Math.round(performance.now() - requested) + 'ms', JSON.stringify(details));
        return details;
      } catch (error) {
        const state = await page.evaluate(() => {
          const browser = document.querySelector('.kanto-browser');
          const surface = browser?.querySelector('.kanto-browser-surface');
          const rect = element => element?.getBoundingClientRect().toJSON();
          return {
            address: browser?.querySelector('input')?.value,
            alert: document.querySelector('[role="alertdialog"], .kanto-browser [role="alert"]')?.innerText,
            busy: surface?.getAttribute('aria-busy'),
            surface: rect(surface),
            pictures: [...(surface?.querySelectorAll('img, canvas') ?? [])].map(element => {
              const width = element.naturalWidth ?? element.width;
              const height = element.naturalHeight ?? element.height;
              const style = getComputedStyle(element);
              const sample = document.createElement('canvas').getContext('2d');
              let pixel;
              if (width && height) {
                try {
                  sample.drawImage(element, width >> 1, height >> 1, 1, 1, 0, 0, 1, 1);
                  pixel = [...sample.getImageData(0, 0, 1, 1).data];
                } catch (error) { pixel = error.message; }
              }
              return {width, height, pixel, class: element.className, rect: rect(element),
                visibility: style.visibility, fit: style.objectFit, position: style.objectPosition};
            }),
          };
        });
        console.error('Browser frame diagnostics:', screen.name, JSON.stringify(state));
        throw error;
      }
    }
    return {page, context, act, role, button, heading, notice, click, ready, dismissQuestion, goto, ok, app, openChat, surface, browserPane, reportSend};
  }
  async function newPage(session, screen = {}, signal) {
    const context = await browser.newContext({viewport: screen.width ? {width: screen.width, height: screen.height ?? 900}
      : screen.resized ? {width: screen.view === 'new-divider' ? 1024 : 1200, height: 900}
      : screen.layout === 'phone' ? {width: 390, height: 844} : {width: 1440, height: screen.short ? 560 : 900},
      deviceScaleFactor: 1, isMobile: screen.layout === 'phone', hasTouch: screen.layout === 'phone',
      colorScheme: screen.light ? 'light' : 'dark', serviceWorkers: 'block',
      ...(cookies ? {storageState: {cookies, origins: []}} : {})});
    session.context = context;
    if (signal?.aborted) {
      await closeContext(session);
      signal.throwIfAborted();
    }
    context.setDefaultTimeout(15000);
    context.setDefaultNavigationTimeout(30000);
    await context.route('**/*', route => [origin, local].includes(new URL(route.request().url()).origin)
      ? route.continue() : route.abort());
    const page = await context.newPage();
    page.on('pageerror', error => session.pageErrors.push(error.stack || error.message || String(error)));
    // Rust's panic hook can print the underlying reason before WASM throws
    // a generic "unreachable". Save it with the exception, not as a failure by itself.
    page.on('console', message => {
      if (message.type() !== 'error') return;
      session.consoleErrors.push(message.text());
      if (session.consoleErrors.length > 12) session.consoleErrors.shift();
    });
    page.on('response', response => {
      const path = new URL(response.url()).pathname;
      session.responses.push([response.request().method(), path, response.status()]);
      if (session.responses.length > 20) session.responses.shift();
      if (/^\/api\/projects\/terminal\/(start|read)$/.test(path) && response.ok()) {
        const previous = session.terminalFailure;
        session.terminalFailure = Promise.all([previous, response.json().catch(() => null)])
          .then(([seen, reply]) => {
            const status = reply?.Ok?.status;
            if (!seen && status?.phase === 'failed') {
              const detail = status.detail || 'Failed';
              console.error('Capture terminal:', screen.name, detail);
              return detail;
            }
            return seen;
          });
      }
      if (response.status() >= 400 && response.url().startsWith(origin + '/api/')) {
        console.error('Capture HTTP:', screen.name ?? 'setup', response.status(), response.url());
        if (path === '/api/browser/session') {
          let action;
          try {
            const intent = response.request().postDataJSON()?.request?.action;
            action = [intent?.action, intent?.control, intent?.command?.action].filter(Boolean).join('/');
          } catch { action = '(request body unavailable)'; }
          console.error('Browser session HTTP failure:', screen.name, action, response.status());
          void response.text().then(
            body => console.error('Browser session response:', screen.name, action, body.slice(0, 500)),
            error => console.error('Browser session response unavailable:', screen.name, action, error.message));
        }
        if (path === '/api/projects/git/query' && !session.gitError) {
          session.gitError = true;
          void response.text().then(body => console.error('Capture git query:', screen.name ?? 'setup', body.slice(0, 400)), () => {});
        }
      }
    });
    // These are real saved browser preferences, isolated per screenshot context.
    await page.addInitScript(({light, background, action, codemodeScript}) => {
      localStorage.setItem('kanto.appearance', JSON.stringify({theme: light ? 'light' : 'dark'}));
      // Setup shows once on each new device; every capture context is one.
      localStorage.setItem('kanto.setup-seen.json', 'true');
      if (codemodeScript) {
        localStorage.setItem('kanto.device-experience.json', JSON.stringify({
          chat: {codemode_calls: 'script', tool_calls: 'full'},
        }));
      }
      if (background === 'plain') localStorage.setItem('kanto.chat-background', 'null');
      if (action === 'shortcut-save' || action === 'leader-save-refused') {
        const setItem = Storage.prototype.setItem;
        Storage.prototype.setItem = function (key, value) {
          if (key === 'kanto.shortcuts') throw new DOMException('Storage denied', 'QuotaExceededError');
          return setItem.call(this, key, value);
        };
      }
    }, {light: screen.light, background: screen.background, action: screen.action, codemodeScript: screen.codemodeScript});
    return pageActions(session, screen, page, context, signal);
  }
  try {
    browser = await chromium.connect(server.wsEndpoint(), {timeout: 15000});
    const {page, context, goto, ok, button, ready, act, openChat} = await newPage(setup);
    await goto('/');
    const token = (await readFile(`${state}/data/initialization-token`, 'utf8')).trim();
    await ok('/api/provider/setup/complete', {request: {initialization_token: token,
      username: 'morgan', password: 'disposable capture password'}}, false);
    const {binding} = await ok('/api/auth/status', {}, false);
    headers = {origin, 'x-kanto-runtime': binding.runtime_id,
      'x-kanto-principal': binding.principal_id, 'x-kanto-session': binding.session_id};
    // A fresh machine opens the full-window Setup flow over the app as soon as
    // it reads no setup outcome, which covers every control the recipes click.
    // Record Skip setup, as the app's own Skip button does, before any page loads.
    await act('API /api/setup/complete', async () => {
      const reply = await context.request.post(`${origin}/api/setup/complete`, {headers, data: {outcome: 'skipped'}, timeout: 15000});
      assert.equal(reply.status(), 200, `/api/setup/complete: ${await reply.text()}`);
    });
    account = await ok('/api/provider/accounts/connect', {request: {operation_id: 'capture-connect', expected_revision: null,
      id: '', provider_id: 'custom', label: providerName, credential: JSON.stringify({api_key: 'capture-only',
        models_url: `${local}/models`, inference_url: `${local}/chat/completions`, protocol: 'openai_compatible'})}});
    assert(account.credential_present && account.enabled, 'local provider validation');
    const catalog = await ok('/api/provider/models', {provider_id: 'custom', account_id: account.id});
    assert(catalog.models.some(model => model.id === modelId), 'local model was discovered');
    config = await ok('/api/app/configuration/load');
    const main = config.agents.find(agent => agent.is_main_agent);
    assert.equal(main.id, 'coding', 'fresh fixture uses the stable built-in lead identity');
    Object.assign(main, {provider: 'custom', model: modelId, prompt: 'Delegate the review to a subagent.'});
    // Agent names are unique and the built-in reviewer starts as "Reviewer".
    config.agents.find(agent => agent.id === 'reviewer').name = 'Auto review';
    config.agents.push({...main, id: 'research-reviewer', name: 'Reviewer', is_main_agent: false,
      is_subagent: true, prompt: 'Give a short review of the project notes.'});
    if (screens.some(screen => screen.view === 'subagent-bar' || screen.mixed)) {
      config.agents.push({...config.agents.at(-1), id: 'capture-worker', name: 'Writer'});
      for (const [number, name] of [[2, 'Researcher'], [3, 'Verifier']]) {
        config.agents.push({...config.agents.at(-1), id: `capture-worker-${number}`, name});
      }
    }
    config.preferences.subagents_enabled = true;
    // Codemode is a model rule; "*" is the default every model follows.
    const rules = config.preferences.model_rules ?? {};
    rules['*'] = {...(rules['*'] ?? {}), codemode: screens.some(screen => screen.codemodeScript) ? 'only' : 'off'};
    config.preferences.model_rules = rules;
    config.default_runtime = {
      agent_id: main.id, provider_id: 'custom', model_id: modelId, thinking_variant: 'Default',
      model_selection: {kind: 'direct', provider_id: 'custom', account_id: account.id,
        model_id: modelId, protocol: 'OpenAiCompatible'},
    };
    await ok('/api/app/configuration/save', {configuration: config});
    await mkdir(projectFolder, {recursive: true});
    await writeFile(`${projectFolder}/notes.txt`, 'Review the new chat screen.\n');
    if (screens.some(screen => screen.view === 'branch-picker' || (screen.view === 'editor' && screen.layout !== 'phone'))) {
      const git = (args, env = {}) => execFileSync('git', ['-C', projectFolder,
        '-c', 'user.name=Capture', '-c', 'user.email=capture@example.invalid', '-c', 'commit.gpgsign=false',
        ...args], {timeout: 5000, env: {...process.env, ...env}});
      git(['init', '-q', '-b', 'main']);
      // A short real history, oldest first, for the branch picker and the Editor's History list.
      for (const [days, subject] of [[6, 'Start research notes'], [4, 'Review sampling intervals'],
        [2, 'Keep units with source comparisons'], [1, 'Add an empty window to the fixtures']]) {
        const date = new Date(Date.now() - days * 86_400_000).toISOString();
        git(['commit', '-q', '--allow-empty', '-m', subject], {GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date});
      }
    }
    if (screens.some(screen => screen.view === 'editor' && screen.layout === 'phone')) {
      await writeFile(`${projectFolder}/${sampleFile}`, sampleLines.join('\n') + '\n');
    }
    if (screens.some(screen => screen.editorPhase === 'markdown')) {
      await writeFile(`${projectFolder}/README.md`, '# Chat screen\n\nReview the **new chat** screen before the release.\n\n- Tabs follow the mock\n- The side panel opens on the right\n\n```sh\nkanto web\n```\n');
    }
    if (screens.some(screen => screen.section === 'skills')) {
      for (const [folder, name, description] of [
        [`${state}/home/.agents/skills`, 'summarize', 'Summarize the key findings from notes.'],
        [`${projectFolder}/.agents/skills`, 'review-checklist', 'Check a change before review.'],
      ]) {
        await mkdir(`${folder}/${name}`, {recursive: true});
        await writeFile(`${folder}/${name}/SKILL.md`, `---\nname: ${name}\ndescription: ${description}\n---\nRead the notes and list the findings.\n`);
      }
    }
    if (screens.some(screen => ['mention', 'paste'].includes(screen.view))) {
      for (const path of ['research/pipeline.py', 'src/research/pipeline.py', 'tests/test_pipeline.py', 'data/samples/river.csv']) {
        await mkdir(`${projectFolder}/${path.slice(0, path.lastIndexOf('/'))}`, {recursive: true});
        await writeFile(`${projectFolder}/${path}`, '');
      }
    }
    if (screens.some(screen => screen.globalSkill)) {
      const source = `${state}/capture-skills`;
      await mkdir(`${source}/review-notes`, {recursive: true});
      await writeFile(`${source}/review-notes/SKILL.md`,
        '---\nname: review-notes\ndescription: Review project notes.\n---\nSummarize the notes.\n');
      await ok('/api/settings/skills/install', {request: {
        source, name: 'review-notes', scope: 'personal', project_directory_id: null,
      }});
    }
    chat = await ok('/api/app/chat/create', {title: 'Review the chat screen'});
    if (screens.some(screen => screen.reopen)) {
      emptyChat = await ok('/api/app/chat/create', {title: 'New conversation'});
    }
    project = await ok('/api/projects/open', {target: {Create: {title: projectTitle, path: projectFolder}}, chat_id: chat});
    // The Chats tab lists chats outside projects, as in the mock; the review chat sits in its project.
    if (screens.some(screen => screen.view === 'sidebar' && screen.title === 'Chats' && !screen.rowStatus)) {
      looseChat = await ok('/api/app/chat/create', {title: 'Plan the reading list'});
    }
    if (screens.some(screen => screen.section === 'tools')) {
      const current = await ok('/api/settings/permissions/load');
      if (current.tools.includes('file_write')) {
        const rule = {tool: 'file_write', approval: 'off',
          projects: null, paths: null, programs: null, hosts: null};
        const policy = {...current.policy, rules: [...current.policy.rules.filter(row => row.tool !== rule.tool), rule]};
        const saved = await ok('/api/settings/permissions/save', {request: {expected_revision: current.revision, policy}});
        assert.deepEqual(saved.policy.rules.find(row => row.tool === rule.tool), rule);
        assert.equal(saved.policy.internet, current.policy.internet);
      }
    }
    if (screens.some(screen => screen.section === 'extensions')) {
      await ok('/api/settings/extensions/install', {request: {expected_revision: null, bundle: {
        kind: 'instructions', id: 'review-notes', name: 'Review notes', version: '1',
        text: 'Summarize the change and list the checks you ran.',
      }}});
    }
    if (screens.some(screen => screen.section === 'hooks')) {
      const id = await ok('/api/hooks/identity');
      const saved = await ok('/api/hooks/save', {request: {
        id, expected_revision: 0, mutation_id: 'review-checklist',
        draft: {schema_version: 1, name: 'Check for review notes', event: 'before_success',
          scope: {kind: 'project', directory_id: project.selection.directory.id},
          filter: {tool_kinds: [], file_globs: [], outcomes: []},
          action: {kind: 'check', check: {kind: 'file_exists', directory_id: project.selection.directory.id, path: 'notes.txt'}},
          timeout_seconds: 10, failure_policy: 'warn', order: 0},
      }});
      assert.equal(saved.id, id);
      assert.equal(saved.revision, 1);
      assert.equal(saved.enabled, false);
    }
    bot = await ok('/api/bots/create', {draft: {name: 'Helper', avatar_seed: 'capture-helper', agent_id: main.id, provider: 'custom', model: modelId}});
    pool = await ok('/api/provider/pools/save', {request: {pool_id: null, expected_revision: 0, draft: {
      slug: 'local', label: 'Local models', description: '', paused: false,
      members: [{provider_id: 'custom', account_id: account.id, enabled: true, priority: 0, weight: 1}],
      aliases: [{id: null, slug: 'review', label: 'Review', declared_identity: modelId,
        requirements: {operation: 'conversation', input_tokens: 0, output_tokens: 0, input_modalities: ['text'],
          output_modalities: ['text'], tools: true, forced_tool_choice: false, reasoning: null},
        targets: [{id: null, provider_id: 'custom', account_id: account.id, model_id: modelId,
          protocol: 'OpenAiCompatible', enabled: true, priority: 0, weight: 1}]}],
      strategy: 'ordered', max_alternates: 0,
      limits: {concurrent_operations: 1, physical_attempts: null, reserved_tokens: null},
    }}});
    // Keep a successful empty run page from before the first send for the empty recipe.
    let emptyRunPage;
    if (screens.some(screen => screen.emptyTimeline)) {
      const from = Math.floor(Date.now() / 86400000) * 86400;
      emptyRunPage = await ok('/api/runs/list', {request: {from, to: from + 86400, before: null, limit: 50}});
      assert.deepEqual(emptyRunPage, {runs: [], next_before: null});
    }
    // Real admission, tool dispatch and durable completion; never invented rows.
    await goto('/');
    await ready(button('Settings'));
    if (!screens.every(screen => screen.emptyTimeline || screen.codemodeScript)) {
      const started = await ok('/api/v2/agent/run/start', {request: {
        chat_id: chat, prompt: 'Review the chat screen with a subagent.', access_scope: 'read_only',
        agent_id: main.id, preferred_provider_id: 'custom', preferred_model_id: modelId,
      }});
      assert(started.run_id, JSON.stringify(started));
      await openChat(chat, false);
      await ready(page.getByText(answerText, {exact: true}));
      await act('ready completed review', () => button('Stop generating').waitFor({state: 'hidden', timeout: 30000}));
      const tree = await ok('/api/agent/workers', {chat_id: chat});
      assert(tree.workers.length >= 2 && tree.workers.every(worker => worker.status === 'completed'), `finished lead and subagent runs: ${JSON.stringify(tree)}`);
      console.log('PASS: local provider validation; saved project, bot, model pool; completed lead and subagent runs.');
    }
    cookies = (await context.storageState()).cookies;
    await closeContext(setup);
    const sessions = new Map();
    await captureEach(screens, async (screen, signal) => {
      const session = newSession();
      sessions.set(screen, session);
      const start = performance.now();
      if (stopRequested) throw new Error('Capture interrupted.');
      const png = `${output}/${screen.layout}/${screen.name}.png`;
      let barChat, resetBrowserProfiles, cancelBarWorkers, cancelSidebarRun, browserPaint;
      scene: try {
        const {page, context, act, role, button, heading, notice, click, ready, dismissQuestion, goto, ok,
          app, openChat, surface, browserPane, reportSend } = await newPage(session, screen, signal);
        const screenshot = (animations = 'disabled') => act('write PNG', async () => {
          const bytes = await page.screenshot({animations, timeout: 15000});
          if (browserPaint?.pane) {
            // The saved compositor output, not a read from the video canvas.
            const saved = await page.evaluate(async ({png, pane}) => {
              const image = new Image();
              image.src = 'data:image/png;base64,' + png;
              await image.decode();
              const canvas = document.createElement('canvas');
              canvas.width = image.naturalWidth;
              canvas.height = image.naturalHeight;
              const ctx = canvas.getContext('2d');
              ctx.drawImage(image, 0, 0);
              const {x, y, width, height} = pane;
              const neutral = (px, py) => {
                const [r, g, b] = ctx.getImageData(Math.floor(px), Math.floor(py), 1, 1).data;
                return Math.min(r, g, b) >= 226 && Math.max(r, g, b) - Math.min(r, g, b) <= 6;
              };
              const edges = [[x+8, y+8], [x+width-8, y+8], [x+8, y+height-8], [x+width-8, y+height-8]]
                .every(([px, py]) => neutral(px, py));
              const text = ctx.getImageData(x+18, y+18, Math.min(260, width-36), Math.min(150, height-36)).data;
              let ink = 0;
              for (let i = 0; i < text.length; i += 4) {
                if (Math.max(text[i], text[i+1], text[i+2]) < 145) ink++;
              }
              return {edges, ink};
            }, {png: bytes.toString('base64'), pane: browserPaint.pane});
            console.log('Browser saved PNG paint:', screen.name, JSON.stringify(saved));
            assert(saved.edges && saved.ink >= 40, 'saved PNG must contain the pane-filling Browser page and text');
          }
          signal.throwIfAborted();
          await writeFile(`${png}.tmp`, bytes, {signal});
        });
        const checkPage = () => act('browser module/hydration exceptions', () => {
          assert.equal(session.pageErrors.length, 0, session.pageErrors.join('\n\n'));
        });
        cancelBarWorkers = async () => {
          const {workers} = await ok('/api/agent/workers', {chat_id: barChat});
          for (const worker of workers) {
            if (['queued', 'running', 'waiting'].includes(worker.status)) {
              await ok('/api/agent/run/cancel', {run_id: worker.run_id});
            }
          }
        };
        // These read-only views use friendly fixture paths. The server still
        // opens the real disposable project and stores blobs in its own data dir.
        const projectPreview = screen.view === 'project-picker' || screen.section === 'projects';
        const dataPreview = screen.section === 'data';
        const present = async (path, format) => page.route(origin + path, async route => {
          try {
            const response = await route.fetch();
            if (!response.ok()) return route.fulfill({response});
            const json = await response.json();
            format(json.Ok ?? json);
            await route.fulfill({status: response.status(), json});
          } catch (error) {
            console.error(`Capture fixture: ${screen.name} ${path}: ${error.message.split('\n')[0]}`);
            await route.abort();
          }
        });
        const assertToken = async (locator, property, token) => {
          const [actual, expected] = await locator.evaluate((el, {property, token}) => {
            const sample = document.createElement('span');
            sample.style.color = 'var(' + token + ')';
            el.append(sample);
            const pair = [getComputedStyle(el)[property], getComputedStyle(sample).color];
            sample.remove();
            return pair;
          }, {property, token});
          assert.equal(actual, expected, property + ' should use ' + token);
        };
        // Mock: the project chip fills when open; the branch chip also takes the accent border.
        const checkChip = async (trigger, state, accent) => {
          const expanded = state === 'open';
          await ready(trigger.and(page.locator('[aria-expanded="' + expanded + '"]')));
          // Use the final style, not an intermediate transition color.
          await trigger.evaluate(el => Promise.all(el.getAnimations().map(animation => animation.finished.catch(() => {}))));
          assert.equal(await trigger.evaluate(el => getComputedStyle(el).borderTopWidth), '1px');
          if (expanded) {
            await assertToken(trigger, 'backgroundColor', '--selected');
            if (accent) await assertToken(trigger, 'borderTopColor', '--accent');
            else assert.equal(await trigger.evaluate(el => getComputedStyle(el).borderTopColor), 'rgba(0, 0, 0, 0)');
          } else {
            assert.equal(await trigger.evaluate(el => getComputedStyle(el).borderTopColor), 'rgba(0, 0, 0, 0)');
            if (state === 'hover') {
              await assertToken(trigger, 'backgroundColor', '--hover');
            } else {
              assert.equal(await trigger.evaluate(el => getComputedStyle(el).backgroundColor), 'rgba(0, 0, 0, 0)');
            }
          }
        };
        const openCheckoutChip = async (trigger, accent = false) => {
          await page.mouse.move(1, 1);
          await checkChip(trigger, 'rest', accent);
          await trigger.hover();
          await checkChip(trigger, 'hover', accent);
          await click(trigger);
          // Hover outranks the open fill in the mock too; read the open state without it.
          await page.mouse.move(1, 1);
          await checkChip(trigger, 'open', accent);
        };
        const refreshProjectPreview = async () => {
          // First render uses a server snapshot. Opening Add project reads the
          // project lists again, so the owned browser consumes the display-only aliases.
          const reads = Promise.all(['/api/workspaces/list', '/api/app/projects']
            .map(path => page.waitForResponse(response => response.url() === origin + path && response.ok())));
          // Handled now, so a step that fails first is reported, not a driver crash.
          reads.catch(() => {});
          // The project | access pill's panel ends with Add project….
          await click(page.locator('.place-trigger'));
          await click(button('Add project…'));
          const dialog = role('dialog', 'Add project');
          await act('read the refreshed project paths', () => reads);
          await ready(dialog.and(page.locator('[aria-busy="false"]')));
          await act('close Add project', () => dialog.locator('input').first().press('Escape'));
          await act('Add project closes', () => dialog.waitFor({state: 'detached'}));
        };
        if (projectPreview) {
          const shorten = field => rows => {
            const selected = rows.find(row => row[field] === projectFolder);
            assert(selected, 'the authorized projects response contains the disposable workspace');
            selected[field] = displayProjectFolder;
          };
          await present('/api/app/projects', shorten('location'));
          await present('/api/workspaces/list', shorten('path'));
        }
        if (dataPreview) await present('/api/infrastructure/settings', settings => {
          if (settings.storage_path === `${state}/data/blobs`) settings.storage_path = '~/.local/share/kanto/blobs';
        });
        if (screen.reset) {
          const now = Math.floor(Date.now() / 1000);
          const accountId = account.id;
          const benefitId = 'saved';
          const expiresAt = now + 86400;
          // Attention dismissal identity frames account bytes separately
          // from the window or benefit ID.
          const length = Buffer.alloc(8);
          length.writeBigUInt64LE(BigInt(Buffer.byteLength(accountId)));
          const eventKey = id => createHash('sha256')
            .update(length).update(accountId).update(Buffer.from([1])).update(id).digest('hex');
          const quotaKey = `quota:${eventKey('weekly')}`;
          const resetKey = `reset:${expiresAt}:${eventKey(benefitId)}`;
          await page.route('**/api/attention/list', route => route.fulfill({json: {count: 2, copy_count: 0, rows: [
            {event_id: quotaKey, kind: {kind: 'quota_low', account_id: accountId, window: 'Weekly', used_percent: 100, resets_at: null}},
            {event_id: resetKey, kind: {kind: 'reset_expiring', account_id: accountId, benefit_id: benefitId, expires_at: expiresAt}},
          ].map(row => ({...row, bot_id: null, project_id: null, chat_id: null, since: 0, seen: false}))}}));
          await page.route('**/api/provider/usage/accounts', route => route.fulfill({json: [{
            account_id: accountId, provider_id: 'custom', label: providerName, enabled: true,
            plan: null, cached_usage: null, unpriced_credit_quantity: null,
            reset_support: {status: 'supported', protocol: 'test'}, latest_reset: null,
            quota: {provider_id: 'custom', account_id: accountId, verified_subject: null, revision: 1,
              observed_at: now, fresh_until: now + 3600, source: 'test', ordinary_usage_allowed: false, available_reset_count: 1,
              windows: [{window: {id: 'weekly', label: 'Weekly', kind: 'requests', period: {kind: 'weekly'}},
                unit: 'requests', semantics: 'test', model_ids: [], operation: null}],
              benefits: [{id: benefitId, expires_at: now + 86400, affected_windows: ['weekly'], available: true}]},
          }]}));
        }
        if (screen.emptyTimeline) {
          await page.route('**/api/runs/list', route => route.fulfill({json: emptyRunPage}));
        }
        const phone = screen.layout === 'phone';
        if (screen.view === 'schedule-history') {
          const id = '00000000-0000-4000-8000-000000000071';
          const at = 1795222800;
          const runs = [
            ['nothing_changed', 'completed', 'not_sent', null],
            ['done', 'completed', 'sent', null],
            ['skipped', null, 'not_sent', 'The previous run was still going.'],
            ['blocked', 'running', 'unknown', 'Waiting for approval.'],
            ['failed', 'failed', 'unknown', 'The provider returned an error.'],
          ].map(([outcome, execution_status, delivery, reason], n) => ({
            id: `schedule-occurrence-${n}`, schedule_id: id, schedule_revision: 1,
            due_at: at - n * 86400, observed_at: at - n * 86400, manual: n === 0, omitted: 0,
            state: !execution_status ? 'skipped' : 'submitted',
            outcome, delivery, reason, execution_status, source_run_id: null,
            result_through_message_id: null,
            work: execution_status ? {task_id: n + 1, chat_id: chat, run_id: `scheduled-run-${n}`} : null,
          }));
          const schedule = {
            id, revision: 1, retired: false, next_at: at + 86400, last: runs[0], support_reason: null,
            definition: {
              name: 'Nightly review', prompt: 'Review the latest changes.', project_directory_id: null,
              bot_id: null, agent_id: null, paused: false, access_scope: 'read_only',
              selection: {kind: 'direct', provider_id: 'custom', account_id: account.id, model_id: modelId},
              timing: {kind:'daily', timezone:'UTC', hour: 9, minute: 0, ambiguous:'earlier', gap:'skip'},
              overlap:'skip_while_active', missed:{kind:'skip'},
              limits:{model_attempts:5, tool_calls:20, parallel_workers:2, elapsed_seconds:600},
            },
          };
          await page.route('**/api/settings/schedules/list', route => route.fulfill({json: {schedules: [schedule], unavailable: [], next_after: null}}));
          await page.route('**/api/settings/schedules/load', route => route.fulfill({json: schedule}));
          await page.route('**/api/settings/schedules/activity', route => route.fulfill({json: {occurrences: runs, next_before: null}}));
          await app();
          if (phone) await click(button('Open navigation'));
          await click(button('Scheduled'));
          const scheduleRow = button(/Nightly review/);
          await ready(scheduleRow);
          if (screen.listOnly) {
            await screenshot();
            await checkPage();
            break scene;
          }
          // A saved schedule opens as its page (mock SchedulePage): History, then Settings.
          await click(scheduleRow);
          const region = role('region', 'History');
          await ready(region.getByText(/Nothing changed/).first());
          if (screen.editorTab) {
            await click(role('tab', 'Settings'));
            // The limits are fixed answers now, with no section of their own; that screen shows When.
            const section = role('region', {Task: 'Task', When: 'When', Limits: 'When'}[screen.editorTab]);
            await ready(section);
            await act('show the settings section', () => section.scrollIntoViewIfNeeded());
            await screenshot();
            await checkPage();
            break scene;
          }
          if (screen.detail) {
            // A quiet run's row never says Not sent; its page does, with Test run and Open run.
            const run = region.getByRole('button', {name: /Nothing changed/}).first();
            assert.equal(/Not sent/.test(await run.innerText()), false);
            await click(run);
            await ready(button('Open run'));
            await ready(role('region', 'Report'));
            await ready(page.getByText(/Test run/).last());
            await screenshot();
            await checkPage();
            break scene;
          }
          await act('fit the schedule history in the viewport', () => region.scrollIntoViewIfNeeded());
          await screenshot();
          await checkPage();
          break scene;
        }
        if (screen.view === 'settings' || screen.view === 'detail' || screen.view === 'add-provider') {
          const projectDetail = screen.section === 'projects' && screen.view === 'detail';
          const id = screen.section === 'providers' ? account.id : screen.section === 'models' ? pool.id
            : screen.section === 'bots' ? bot.id : screen.section === 'agents' ? main.id
            : null;
          if (projectPreview) {
            await app();
            await refreshProjectPreview();
            await click(button('Settings'));
            await click(page.locator('#settings-destination-projects'));
          } else if (!phone && screen.name.startsWith('s12-usage')) {
            await app();
            await click(page.locator('.sidebar-footer').getByRole('button', {name: 'Usage', exact: true}));
            await act('Usage opens Usage', () => page.waitForURL('**/settings/quota-usage'));
          } else {
            await goto(screen.section ? `/settings/${screen.section}${screen.view === 'detail' ? `/${id}` : ''}` : '/settings');
          }
          const displayPath = page.getByText(displayProjectFolder, {exact: true});
          const projectRow = page.locator('.sk-row-main').filter({has: displayPath});
          if (projectDetail) {
            await click(projectRow);
            // The project page edits its folder in a Path field under Folder.
            const path = role('region', 'Folder').getByRole('textbox', {name: 'Path', exact: true});
            await ready(path);
            assert((await path.inputValue()).endsWith(`/code/${projectSlug}`), 'the project page shows its folder');
          } else if (screen.view === 'detail' && screen.section === 'agents') {
            // An open agent is a page of its own (a region), not a dialog.
            await ready(role('region', screen.title).getByRole('textbox', {name: 'Name', exact: true}));
          } else {
            // An open item names itself twice, in the bar's trail and its page.
            const title = heading(screen.view === 'detail' && screen.section === 'providers' ? 'Custom Provider' : screen.title);
            await ready(screen.view === 'detail' ? title.first() : title);
          }
          if (screen.section === 'providers' && screen.view !== 'detail') {
            await ready(page.getByText(providerName, {exact: true}));
          }
          if (screen.section === 'providers' && screen.view === 'detail' && !screen.action) {
            await act('show the settled provider detail', () =>
              page.getByText('Saving…', {exact: true}).waitFor({state: 'hidden'}));
          }
          if (screen.section === 'projects' && screen.view === 'settings') await ready(projectRow);
          if (screen.section === 'bots' && screen.view === 'settings') await ready(button(/Helper/));
          if (screen.section === 'models' && screen.view === 'settings') await ready(button(/Local models/));
          if (screen.globalSkill) {
            // Personal skills are the mock's "Yours" group, on wide and phone alike.
            await ready(role('region', 'Yours').getByText('review-notes', {exact: true}).first());
          }
          if (screen.section === 'chat') {
            const enabled = page.locator(':enabled');
            await ready(role('switch', 'Paste files as attachments').and(enabled));
            await ready(role('switch', 'Composer at the bottom').and(enabled));
          }
          if (screen.section === 'memory') await ready(role('switch', 'Memory agent'));
          if (screen.section === 'usage') {
            await ready(role('heading', 'Breakdown'));
            await ready(page.getByText(/Last 12 months · [1-9]\d* active day/));
            await ready(page.locator('.sk-cal-grid button:is([data-level="1"], [data-level="2"], [data-level="3"], [data-level="4"])').first());
          }
          if (!phone && screen.section === 'machines') {
            await ready(page.getByText('No paired devices yet', {exact: true}));
          }
          if (screen.section === 'tools') await ready(role('heading', 'Built-in'));
          if (screen.section === 'editor-terminal') await ready(role('heading', 'Editor'));
          if (screen.section === 'secrets') await ready(page.getByText('No secrets yet', {exact: true}));
          if (screen.section === 'network') await ready(button('Add proxy'));
          if (screen.section === 'data') {
            await ready(page.getByText('Usage history', {exact: true}));
            await ready(page.getByText('~/.local/share/kanto/blobs', {exact: true}));
          }
          if (screen.action === 'background') {
            const tiles = role('radiogroup', 'Chat background');
            await act('scroll to Chat background', () => tiles.scrollIntoViewIfNeeded());
            const picture = screen.picture ?? 'Plum garden';
            await click(tiles.getByRole('radio', {name: picture, exact: true}));
            await act(`wait for saved ${picture}`, () => tiles.getByRole('radio', {name: picture, checked: true}).waitFor());
            await act('center background and preview', () => tiles.locator('..').evaluate(el =>
              el.scrollIntoView({block: 'center'})));
            const preview = role('img', 'Chat background preview');
            await ready(preview);
            await act('wait for the selected picture to paint', () => page.waitForFunction(() => {
              const thumb = document.querySelector('.sk-backdrop-tile[aria-checked="true"] .sk-backdrop-thumb');
              const image = document.querySelector('[alt="Chat background preview"], canvas[aria-label="Chat background preview"]');
              if (!thumb || !image) return false;
              const source = image instanceof HTMLImageElement
                ? (image.complete && image.naturalWidth && image.src)
                : image.dataset.paintedSrc;
              return !!source && getComputedStyle(thumb).backgroundImage.includes(source);
            }));
          }
          if (screen.action === 'provider-refresh') {
            await page.route('**/api/provider/accounts/refresh', route => route.fulfill({status: 403, json: 'Not allowed'}));
            await click(page.getByRole('button').filter({
              has: page.getByText(providerName, {exact: true}),
            }));
            await ready(page.getByText("Couldn't refresh the models.", {exact: true}));
            assert.equal(await button('Refresh account').count(), 0);
          }
          if (screen.action === 'provider-save') {
            await act('edit name', () => role('textbox', 'Name').fill('Renamed provider'));
            await page.route('**/api/provider/accounts/update', route => route.fulfill({status: 403, json: 'Not allowed'}));
            await click(button('Save'));
            await ready(page.getByText("Couldn't save the provider.", {exact: true}));
          }
          if (screen.action === 'agent-save') {
            if (!screen.agentPhase) {
              // A new agent opens as its own page; Add agent waits for a name.
              await click(page.locator('.sk-add-row').filter({hasText: /^Add agent$/}));
              const editor = role('region', 'New agent');
              const name = editor.getByRole('textbox', {name: 'Name', exact: true});
              await ready(name);
              const add = editor.locator('.sk-detail-foot').getByRole('button', {name: 'Add agent', exact: true});
              await ready(add.and(page.locator(':disabled')));
              await screenshot();
            } else {
              // Both layouts start on the roster. An existing agent saves on its own
              // shortly after typing stops; a refused save keeps the typed name.
              await click(page.locator('.sk-row-main').filter({has: page.getByText('Sisyphus', {exact: true})}).first());
              const editor = role('region', 'Sisyphus');
              const name = editor.getByRole('textbox', {name: 'Name', exact: true});
              const edit = 'Renamed agent';
              await ready(name);
              const submitPath = '/api/app/configuration/operations/submit';
              const route = `**${submitPath}`;
              let release;
              const held = new Promise(resolve => { release = resolve; });
              const submitted = page.waitForRequest(request => request.url().endsWith(submitPath));
              await page.route(route, async route => {
                if (screen.agentPhase === 'pending') await held;
                const {submitted} = route.request().postDataJSON();
                await route.fulfill({status: 200, json: {Rejected: {
                  reference: submitted.reference,
                  expected_revision: submitted.configuration.revision,
                  reason: 'invalid',
                }}});
              });
              try {
                await act('edit the name', () => name.fill(edit));
                await act('autosave sends the edit', () => submitted);
                if (screen.agentPhase === 'pending') await screenshot();
              } finally {
                release();
              }
              const failure = notice(/^Couldn't save this agent\.$/);
              await ready(failure);
              assert.equal(await name.inputValue(), edit);
              // A rejection without field details must not mark a valid field.
              assert.notEqual(await name.getAttribute('aria-invalid'), 'true');
              if (screen.agentPhase !== 'pending') await screenshot();
              await page.unroute(route);
              const retried = 'Renamed agent two';
              await act('save successfully', () => Promise.all([
                page.waitForResponse(response => response.url().endsWith(submitPath) && response.ok()),
                name.fill(retried),
              ]));
              await act('clear save feedback', () => failure.waitFor({state: 'hidden'}));
              await act('confirm saved name', async () => assert((await ok('/api/app/configuration/load')).agents.some(agent => agent.name === retried)));
              await ok('/api/app/configuration/save', {configuration: {...config, revision: (await ok('/api/app/configuration/load')).revision}});
            }
          }
          if (screen.action === 'add-to-chat') {
            await act('show the Add to chat binding', () => page.locator('[id="shortcut-app.composer.addSelection"]').evaluate(row => row.scrollIntoView({block: 'center'})));
          }
          if (screen.action === 'shortcut-save') {
            await click(button('Add keybinding'));
            const editor = role('dialog', 'Add keybinding');
            await act('record shortcut', () => editor.getByRole('button', {name: 'Record shortcut'}).press('Control+Alt+J'));
            await click(editor.getByRole('button', {name: 'Add', exact: true}));
            await ready(notice(/^Couldn't save shortcuts\.$/));
            await ready(editor);
          }
          // The mock's Import row: "Import" over "From a Kanto export file".
          const importRow = page.locator('.sk-row-main').filter({hasText: 'From a Kanto export file'});
          if (screen.action === 'open-import') {
            await click(importRow);
            await ready(role('dialog', 'Import'));
          }
          if (screen.action === 'import' || screen.action === 'too-large') {
            let backup;
            if (screen.action === 'import') {
              const exported = await ok('/api/data-maintenance/backup/export', {request: {scope: 'agent_profiles'}});
              const agent = exported.data.agent_profiles[0];
              exported.data.agent_profiles = [{
                id: 'imported-copy-editor', name: 'Copy editor', description: agent.description,
                instructions: agent.instructions, provider: agent.provider, model: agent.model,
                thinking_variant: agent.thinking_variant,
              }];
              exported.sha256 = createHash('sha256').update(JSON.stringify([
                exported.format_version, exported.exported_at, exported.data, exported.exclusions,
              ])).digest('hex');
              backup = Buffer.from(JSON.stringify(exported));
            } else {
              backup = Buffer.alloc(8 * 1024 * 1024 + 1, ' ');
            }
            await click(phone ? button('Import') : importRow);
            const dialog = role('dialog', phone ? 'Import an export' : 'Import');
            await act('choose backup', () => dialog.locator('input[type=file]').setInputFiles(
              {name: 'kanto-export.json', mimeType: 'application/json', buffer: backup}));
            if (screen.action === 'too-large') {
              await ready(notice(/^That file is over 8 MiB\.$/));
              await ready(dialog);
            } else {
              await click(dialog.getByRole('button', {name: 'Preview', exact: true}));
              const apply = dialog.getByRole('button', {name: 'Import', exact: true});
              if (screen.importPhase) {
                await ready(apply);
                const width = (await apply.boundingBox()).width;
                let release;
                const held = new Promise(resolve => { release = resolve; });
                await page.route('**/api/data-maintenance/import/apply', async route => {
                  if (screen.importPhase === 'pending') await held;
                  await route.fulfill({status: 403, json: 'Not allowed'});
                });
                try {
                  await click(apply);
                  if (screen.importPhase === 'pending') {
                    await ready(apply.and(page.locator(':disabled[aria-busy="true"]')));
                    await ready(apply.locator('.sk-busy-spinner'));
                    assert.equal((await apply.boundingBox()).width, width);
                    await screenshot();
                  }
                } finally {
                  release();
                }
                await ready(notice(/^Couldn't import$/));
              } else {
                await click(apply);
                await ready(page.getByText(/^Imported \d+ agents?$/));
              }
            }
          }
          if (screen.view === 'add-provider') {
            await click(button('Add provider'));
            await ready(role('dialog', 'Add provider'));
            if (screen.method) await click(role('dialog', 'Add provider').getByRole('button', {name: 'Claude', exact: true}));
          }
        } else if (screen.view === 'new-bot') {
          await app();
          await click(button('Open navigation'));
          await click(role('tab', 'Bots'));
          await click(button('New bot'));
          const editor = role('region', 'New bot');
          await ready(editor.getByLabel('Name', {exact: true}));
          await ready(page.locator('#mobile-navigation-drawer.open'));
          await ready(editor.getByLabel('Bot model', {exact: true}));
          await ready(editor.getByRole('region', {name: 'Instructions', exact: true}));
        } else if (screen.view === 'question') {
          const questionChat = await ok('/api/app/chat/create', {title: 'Review the results'});
          await openChat(questionChat, phone);
          const first = 'Mark them provisional';
          const next = 'Where should the rule be noted?';
          const rowLead = name => page.locator('.asked-row').getByText(name, {exact: true});
          const band = page.getByRole('group', {name: / asks$/});
          const panel = step => band.getByRole('radiogroup', {name: step, exact: true});
          const pick = name => band.getByRole('radio', {name, exact: false});
          const special = screen.question === 'header';
          const send = button('Answer the question');
          await act('ask about the results', () => role('textbox', 'Message Kanto Bot').fill(
            special ? 'Ask how to record the results. Pick a sample.' : 'Ask how to record the results.'));
          await click(button('Send message'));
          await ready(band);
          const firstOption = pick(special ? 'The 2025 holdout' : first);
          await ready(firstOption);
          await ready(firstOption.locator('.request-radio'));
          assert.equal(await firstOption.locator('kbd').count(), phone ? 0 : 1);
          if (!special) await ready(firstOption.locator('small').filter({hasText: 'Keep both windows out of the final count.'}));
          await act('replace only the editor', () => role('textbox', 'Message Kanto Bot').waitFor({state: 'hidden'}));
          const field = role('textbox', 'Your answer').and(page.locator(':is(.composer-surface, .mobile-input-pill) textarea'));
          await ready(field);
          assert.equal(await field.getAttribute('placeholder'), 'Type your own answer, or leave this blank to use the selected option');
          await ready(send.and(page.locator('.request-answer:disabled')));
          if (!phone) {
            const card = await band.boundingBox();
            const composer = await page.locator('.composer-surface').boundingBox();
            assert(Math.abs(card.x - composer.x - 22) <= 1);
            assert(Math.abs(composer.x + composer.width - card.x - card.width - 22) <= 1);
          }
          const options = band.locator('.request-options');
          const radios = band.getByRole('radio');
          const isTappable = row => {
            const rect = row.getBoundingClientRect();
            const {top, bottom} = row.parentElement.getBoundingClientRect();
            const center = (rect.left + rect.right) / 2;
            const composerTop = document.querySelector('.mobile-input-pill').getBoundingClientRect().top;
            return rect.top >= top - 1 && rect.bottom <= Math.min(bottom, composerTop) + 1
              && [rect.top + 2, rect.bottom - 2].every(y => row.contains(document.elementFromPoint(center, y)));
          };
          const assertTappable = async option => {
            assert(await option.evaluate(isTappable), `The full option must be tappable: ${await option.innerText()}`);
          };
          const waitTappable = async option => {
            const row = await option.elementHandle();
            try {
              await page.waitForFunction(isTappable, row);
            } finally {
              await row.dispose();
            }
          };
          const scrollOption = option => option.evaluate(row => {
            const list = row.parentElement;
            list.scrollTop += row.getBoundingClientRect().top - list.getBoundingClientRect().top;
          });
          const checkPhoneOptions = () => act('question options clear the composer and can be tapped', async () => {
            for (const option of await radios.all()) {
              // Move only the option list, not the page or the composer.
              await scrollOption(option);
              await assertTappable(option);
            }
            await options.evaluate(list => { list.scrollTop = 0; });
          });
          if (phone && screen.question === 'first') await checkPhoneOptions();
          assert.equal(await band.getByRole('button', {name: /answer/i}).count(), 0);
          // The run goes on while it asks: Stop sits beside Answer.
          await ready(button('Stop generating').and(page.locator('.composer-stop')));
          assert.equal(await band.locator('.request-head svg').count(), 2);
          if (['second', 'other', 'answered'].includes(screen.question)) {
            if (phone) await click(firstOption);
            else await act('choose the first answer with 1', () => band.press('1'));
            await ready(firstOption.and(page.locator('[aria-checked=true]')));
            await ready(send.and(page.locator(':enabled')));
            if (phone) await click(send);
            else await act('advance with Enter', () => band.press('Enter'));
            await ready(panel(next));
            if (screen.question !== 'second') {
              await click(band.getByRole('button', {name: 'Back', exact: true}));
              await ready(firstOption.and(page.locator('[aria-checked=true]')));
              await ready(band.and(page.locator(':focus')));
              await act('advance again with Enter after Back', () => page.keyboard.press('Enter'));
              await ready(panel(next));
              if (screen.question === 'answered') {
                // Typing overrides a selected option without sending a chat message.
                await click(pick('README.md'));
                await field.fill('docs/results.md');
                await click(send);
                await ready(role('textbox', 'Message Kanto Bot'));
                await ready(page.locator('.asked-row[data-outcome=answered] .asked-answer')
                  .filter({hasText: /^docs\/results\.md$/}));
              } else {
                await click(pick('Something else'));
                await ready(field.and(page.locator(':focus')));
                await ready(pick('Something else').and(page.locator('[aria-checked=true]')));
              }
            }
          } else if (screen.question === 'dismissed') {
            if (phone) await dismissQuestion();
            else {
              await act('dismiss using Escape', () => band.press('Escape'));
              await ready(rowLead('Dismissed'));
            }
          } else if (screen.question === 'stopped') {
            const {workers} = await ok('/api/agent/workers', {chat_id: questionChat});
            const run = workers.find(worker => worker.depth === 0 && ['waiting', 'running'].includes(worker.status));
            assert(run, 'the question belongs to an active lead run');
            await ok('/api/agent/run/cancel', {run_id: run.run_id});
            await ready(rowLead('Not answered'));
            await ready(role('textbox', 'Message Kanto Bot'));
          } else if (screen.question === 'folded') {
            await click(button('Hide options'));
            await ready(button('Show options').and(page.locator('[aria-expanded=false]')));
            assert.equal(await band.getByRole('radio').count(), 0);
            await ready(send.and(page.locator(':disabled')));
          } else if (screen.question === 'compact') {
            await act('shorten the phone viewport while the question is open', () =>
              page.setViewportSize({width: 390, height: 320}));
            await act('wait for the compact question list to fit the resized chat', () =>
              page.waitForFunction(() => {
                const list = document.querySelector('.phone-request .request-options');
                const chat = list?.closest('.kanto-workbench-conversation');
                const header = chat?.querySelector('.mobile-pane-heading');
                const card = list?.closest('.request-bar');
                return header && card.getBoundingClientRect().top >= header.getBoundingClientRect().bottom - 1
                  && list.clientHeight < list.scrollHeight;
              }));
            const scrollTop = () => options.evaluate(list => list.scrollTop);
            const pinned = () => band.evaluate(card =>
              ['.request-head', '.request-question'].map(selector => card.querySelector(selector).getBoundingClientRect().top));
            const positions = await pinned();
            assert.equal(await scrollTop(), 0, 'options start at the top');
            assert.equal(await radios.count(), 4);
            await assertTappable(firstOption);
            await checkPhoneOptions();
            await act('number and arrow keys reveal their selected options', async () => {
              await band.press('3');
              const third = radios.nth(2);
              await ready(third.and(page.locator('[aria-checked=true]')));
              await page.waitForFunction(() => document.querySelector('.phone-request .request-options').scrollTop > 0);
              await waitTappable(third);
              await band.press('ArrowDown');
              await ready(radios.last().and(page.locator('[aria-checked=true]')));
              await waitTappable(radios.last());
              await band.press('ArrowDown');
              await ready(firstOption.and(page.locator('[aria-checked=true]')));
              await page.waitForFunction(() => document.querySelector('.phone-request .request-options').scrollTop === 0);
              await assertTappable(firstOption);
              assert.deepEqual(await pinned(), positions, 'scrolling never moves the header or question');
            });
            await act('scroll and tap each compact option above the composer', async () => {
              for (const option of await radios.all()) {
                await scrollOption(option);
                await assertTappable(option);
                // Tap by coordinates so Playwright cannot scroll the row into view for us.
                const rect = await option.boundingBox();
                await page.touchscreen.tap(rect.x + rect.width / 2, rect.y + rect.height / 2);
                await ready(option.and(page.locator('[aria-checked=true]')));
                assert.deepEqual(await pinned(), positions);
              }
            });
            // The selection survives Back, but the remounted list starts at the top.
            await band.press('3');
            await ready(radios.nth(2).and(page.locator('[aria-checked=true]')));
            await waitTappable(radios.nth(2));
            await click(send);
            await ready(panel(next));
            assert.equal(await scrollTop(), 0);
            await click(band.getByRole('button', {name: 'Back', exact: true}));
            await ready(radios.nth(2).and(page.locator('[aria-checked=true]')));
            assert.equal(await scrollTop(), 0);
            await assertTappable(firstOption);
            await band.press('1');
            await ready(firstOption.and(page.locator('[aria-checked=true]')));
          } else if (special) {
            await ready(band.locator('.request-head').getByText(main.name, {exact: true}));
          }
        } else if (screen.view === 'chat') {
          await openChat(chat, phone);
          if (!screen.codemodeScript) await ready(role('region', 'Conversation')
            .locator('[data-answer-text]').getByText(answerText, {exact: true}));
          if (screen.spawnedAgent) {
            const fold = page.locator('.activity-line[title="Show steps"]');
            if (await fold.count()) await click(fold.first());
            const worker = role('region', 'Conversation').locator('[data-agent-working="false"]')
              .filter({has: page.locator('.agent-transcript-role').getByText('Reviewer', {exact: true})});
            await ready(worker.getByText('· Read the project notes and give a short summary.', {exact: true}));
            assert.equal(await worker.locator('.agent-face, svg').count(), 0);
            assert(!/Spawned agent/.test(await worker.innerText()));
          }
          if (screen.notice) {
            const noticeChat = await ok('/api/app/chat/create', {title: 'Review the project notes'});
            await openChat(noticeChat, phone);
            await act('enter the run notice prompt', () => role('textbox', 'Message Kanto Bot').fill(`Capture run notice: ${screen.notice}`));
            await click(button('Send message'));
            if (screen.notice === 'failed') {
              const failure = role('region', 'Conversation').locator('.run-notice[data-type="failed"]');
              await ready(failure);
              await button('Stop generating').waitFor({state: 'detached'});
              assert.equal(await failure.count(), 1, 'one failure status for this turn');
            } else if (screen.notice === 'retry') {
              await ready(role('region', 'Conversation').getByText(/retrying in \d+s/i));
            } else {
              await ready(role('region', 'Conversation').locator('.run-notice[data-type="limit"]').getByText('Usage limit', {exact: true}));
              await click(button('Resume at reset'));
              await ready(button('Resume at reset').and(page.locator('[aria-pressed="true"]')));
              // The mock's limit line says "Switch account" (RunNotice.svelte).
              const alternate = button('Switch account');
              await click(alternate);
              await ready(page.getByText('No other account', {exact: true}));
              const choices = phone ? page.locator('.limit-choices')
                : role('group', 'Switch account').and(page.locator(':popover-open'));
              const menuLink = choices.getByRole('button', {name: 'Models', exact: true});
              await act('verify the account menu is painted, not clipped', async () => {
                await ready(menuLink);
                const inView = await menuLink.evaluate(element => {
                  const rect = element.getBoundingClientRect();
                  return element.contains(document.elementFromPoint(
                    rect.left + rect.width / 2, rect.top + rect.height / 2));
                });
                assert(inView, 'the expanded account menu must not be clipped or covered');
              });
            }
          } else if (screen.activity === 'open') {
            await click(page.locator('.activity-line[title="Show steps"]'));
            const steps = page.locator('.activity-step');
            const rows = [
              steps.locator('.work-card .tool-head'),
              steps.locator('button[title^="Read notes.txt · "]'),
              steps.locator('button[title^="Read missing.txt · "]'),
            ];
            for (const row of rows) await ready(row);
            await act('verify equal activity row spacing', async () => {
              const centers = await Promise.all(rows.map(row => row.evaluate(element => {
                const bounds = element.getBoundingClientRect();
                return bounds.top + bounds.height / 2;
              })));
              const gaps = [centers[1] - centers[0], centers[2] - centers[1]];
              console.log(`Activity row spacing: ${screen.name} ${gaps.join(', ')}px`);
              assert(gaps[0] > 0 && Math.abs(gaps[0] - gaps[1]) <= 1, 'activity rows have even spacing');
            });
          } else if (screen.activity === 'live') {
            const waitingChat = await ok('/api/app/chat/create', {title: 'Review the project notes'});
            await ok('/api/projects/open', {target: {Saved: project.selection.record.id}, chat_id: waitingChat});
            await openChat(waitingChat, phone);
            if (!phone) await ready(page.locator('.place-trigger').filter({hasText: projectTitle}));
            activityReview = true;
            await act('start another review', () => role('textbox', 'Message Kanto Bot').fill('Wait for the review.'));
            await click(button('Send message'));
            const fold = page.locator('.activity-line').filter({has: page.locator('.activity-label[aria-live="polite"]')});
            const openFold = fold.and(page.locator('[aria-expanded="true"]'));
            const closedFold = fold.and(page.locator('[aria-expanded="false"]'));
            const note = page.locator('.activity-step').getByText('notes.txt', {exact: false}).first();
            await ready(fold.and(page.locator('button')));
            await ready(fold.locator('.activity-time'));
            const initialTime = await fold.locator('.activity-time').textContent();
            await act('advance the live clock', () => fold.locator('.activity-time').filter({hasNotText: initialTime}).waitFor());
            if (await closedFold.isVisible()) await click(closedFold);
            await ready(note);
            await click(openFold);
            await ready(closedFold);
            await act('hide the live step', () => note.waitFor({state: 'hidden'}));
            await click(closedFold);
            await ready(note);
          } else if (screen.codemodeScript) {
            await role('textbox', 'Message Kanto Bot').fill(scriptPrompt);
            await click(button('Send message'));
            const conversation = role('region', 'Conversation');
            await ready(conversation.locator('[data-answer-text]').getByText(scriptAnswer, {exact: true}));
            await button('Stop generating').waitFor({state: 'detached'});
            const script = conversation.locator('.codemode-call');
            const activity = conversation.locator('.activity-line[title="Show steps"]');
            const foldedTools = conversation.getByRole('button', {name: /\. Show tool calls$/});
            const scriptOrFold = script.or(activity).or(foldedTools).first();
            try {
              await ready(scriptOrFold);
            } catch (error) {
              const {entries} = await ok('/api/conversations/transcript', {request: {
                chat_id: chat, before: null, through: Number.MAX_SAFE_INTEGER, limit: 20,
              }});
              console.error('Capture script:', screen.name, JSON.stringify({
                rows: entries.map(({message}) => [message.role, message.tool_name, message.tool_success]),
                controls: await conversation.getByRole('button').allTextContents(),
              }));
              throw error;
            }
            if (!await script.isVisible() && await activity.isVisible()) await click(activity);
            if (!await script.isVisible() && await foldedTools.isVisible()) await click(foldedTools);
            const scriptToggle = script.getByRole('button').and(page.getByTitle('Script', {exact: true}));
            await ready(scriptToggle);
            if (await scriptToggle.getAttribute('aria-expanded') === 'false') await click(scriptToggle);
            await ready(script.getByLabel('Script', {exact: true}));
            await ready(script.getByText('54', {exact: true}));
          }
        } else if (screen.view === 'terminal' || screen.view === 'editor') {
          await openChat(chat, phone);
          if (screen.view === 'terminal') {
            await surface('Terminal', phone);
            const terminal = role('region', 'Project host terminal');
            await ready(terminal);
            // The terminal starts by itself when shown.
            const failed = terminal.getByRole('status').filter({hasText: /^Failed$/});
            await act('ready terminal output', async () => {
              await terminal.locator('.kanto-terminal-row').first().or(failed).first().waitFor({state: 'visible'});
              if (await failed.isVisible()) throw new Error(await session.terminalFailure || "Couldn't start the supervised terminal.");
            });
          } else {
            await surface('Editor', phone);
            // With no file open the side panel lists the project; a phone shows it over the code.
            const projectFiles = role('tree', 'Project files');
            await ready(projectFiles);
            if (phone) {
              await click(projectFiles.getByRole('treeitem', {name: sampleFile, exact: true}));
              await act('the selected file closes the file list', () => projectFiles.waitFor({state: 'hidden'}));
            } else {
              await click(button('Go to file'));
              const file = role('combobox', 'Go to file');
              await file.fill(screen.editorPhase === 'markdown' ? 'README.md' : 'notes.txt');
              await file.press('Enter');
            }
            if (screen.editorPhase === 'markdown') {
              await ready(role('region', 'Preview').getByText('Review the', {exact: false}));
            } else {
              const source = page.locator('.kanto-editor-source-line');
              await ready(source.filter({hasText: phone ? 'def complete_windows(' : 'Review the new chat screen.'}));
              if (phone) await ready(source.filter({hasText: 'yield sum(window) / len(window)'}));
            }
            if (screen.filesSheet) {
              await click(button('Files'));
              await ready(role('dialog', 'Files').locator('.phone-tool-name').getByText(sampleFile, {exact: true}));
            } else if (screen.editorPhase === 'history') {
              const history = role('group', 'Side panel').getByRole('button', {name: 'History', exact: true});
              if (!await history.isVisible()) await click(page.locator('.kanto-editor-files-toggle'));
              const refused = [];
              const watch = response => {
                if (response.url().endsWith('/api/projects/git/query') && !response.ok()) refused.push(response);
              };
              const commits = role('list', 'Commits');
              const unloaded = commits.getByText("Couldn't load history", {exact: true});
              page.on('response', watch);
              try {
                await click(history);
                await ready(commits.locator('.kanto-history-row').first().or(unloaded));
              } finally {
                page.off('response', watch);
              }
              if (await unloaded.isVisible()) {
                const detail = refused.length
                  ? `HTTP ${refused[0].status()}: ${(await refused[0].text().catch(() => '')).slice(0, 300)}`
                  : 'no refused Git request';
                // Every Git read except Checkout runs a supervised command; like the terminal,
                // a builder without a user systemd manager cannot run one.
                if (noSupervision) throw new ScreenSkipped(`supervised Git commands are unavailable here (${noSupervision}); the daemon said: ${detail}`);
                throw new Error(`Couldn't load history (${detail})`);
              }
            } else if (screen.editorPhase === 'assist') {
              await click(page.locator('.kanto-editor-language > summary'));
              await ready(page.locator('.kanto-editor-language-body').getByText('Code assistance', {exact: true}));
            } else if (screen.editorPhase === 'below') {
              await click(page.locator('.kanto-workbench-terminal-toggle-button'));
              await ready(page.locator('.kanto-workspace-terminal-slot[data-placement="bottom"]:not([hidden])'));
            }
          }
        } else if (screen.view === 'bot') {
          await app();
          await click(button('Open navigation'));
          await click(role('tab', 'Bots'));
          const botRow = button('Open Helper');
          if (screen.menu) {
            await act('open bot options', () => botRow.click({button: 'right'}));
            await ready(page.getByRole('heading', {name: 'Helper', exact: true}).last());
          } else {
            // A bot with no chat yet opens a new one with it (mock openBot).
            await click(botRow);
            await role('tab', 'Bots').waitFor({state: 'hidden'});
            await ready(role('textbox', 'Message Kanto Bot'));
          }
        } else if (screen.view === 'new-divider') {
          const unread = await ok('/api/app/chat/create', {title: 'Review the latest results'});
          // Produce real messages without displaying (and acknowledging) them.
          const started = await ok('/api/v2/agent/run/start', {request: {
            chat_id: unread, prompt: 'Review the latest results.', access_scope: 'read_only',
            agent_id: main.id, preferred_provider_id: 'custom', preferred_model_id: modelId,
          }});
          await act('wait for the off-screen review to settle', async () => {
            const deadline = performance.now() + 15000;
            while (performance.now() < deadline) {
              const {workers} = await ok('/api/agent/workers', {chat_id: unread});
              const root = workers.find(worker => worker.run_id === started.run_id);
              if (root?.status === 'completed') return;
              assert(!root || ['queued', 'running', 'waiting'].includes(root.status),
                'the off-screen review has to finish successfully');
              await new Promise(resolve => setTimeout(resolve, 100));
            }
            throw Error("Couldn't finish the off-screen review.");
          });
          async function unreadSummary() {
            const {chats} = await ok('/api/conversations/page', {
              request: {group: 'All', query: '', after: null, limit: 100},
            });
            return chats.find(row => row.id === unread);
          }
          const summary = await unreadSummary();
          assert(summary?.last_message_id > 0, 'the completed review has a stored transcript');
          const {entries} = await ok('/api/conversations/transcript', {
            request: {chat_id: unread, before: null, through: summary.last_message_id, limit: 20},
          });
          const first = entries.find(e => e.message.role === 'user').message.id;
          const last = entries.at(-1).message.id;
          assert(last > first);
          const path = '/api/chats/' + unread + '/read';
          const mark = await context.request.put(origin + path, {headers, data: {through: first}});
          assert(mark.ok(), await mark.text());
          const boundary = await unreadSummary();
          assert.equal(boundary.seen_through, first, 'only the first stored message has been seen');
          if (screen.reopen) await openChat(emptyChat, phone);
          await openChat(unread, phone);
          const divider = role('separator', 'New messages');
          await ready(divider);
          await act('reveal the new divider', () => page.waitForFunction(() => {
            const divider = document.querySelector('.new-divider');
            const port = divider?.closest('.chat-scroll-area');
            const box = divider?.getBoundingClientRect(), frame = port?.getBoundingClientRect();
            return !!(box && frame && box.top >= frame.top && box.bottom <= frame.bottom);
          }));
          await act('wait for the opened chat to be marked seen', async () => {
            const deadline = performance.now() + 10000;
            let seen;
            do {
              signal?.throwIfAborted();
              seen = (await unreadSummary()).seen_through;
              if (seen === last) return;
              await new Promise(resolve => setTimeout(resolve, 100));
            } while (performance.now() < deadline);
            assert.equal(seen, last, 'the chat was marked seen through the last stored message');
          });
        } else if (screen.view === 'selection') {
          await openChat(chat, phone);
          const composer = role('textbox', 'Message Kanto Bot');
          const phase = screen.phase;
          const select = async (first, last = first) => first.evaluate((start, end) => {
            const selection = getSelection();
            const range = document.createRange();
            range.setStart(start, 0);
            range.setEnd(end ?? start, (end ?? start).childNodes.length);
            selection.removeAllRanges();
            selection.addRange(range);
          }, last === first ? null : await last.elementHandle());
          if (phase.startsWith('quote')) {
            const transcript = role('region', 'Conversation');
            const answer = transcript.locator('[data-answer-text] .transcript-markdown p').filter({hasText: /^The review is finished\.$/}).last();
            await ready(answer);
            if (!phone) {
              await composer.press('Control+Shift+E');
              const toast = notice(/^Select some text first\.$/);
              await ready(toast);
              await toast.waitFor({state: 'hidden'});
              await transcript.focus();
            }
            await answer.scrollIntoViewIfNeeded();
            await act('select an answer', () => select(answer));
            const quote = page.locator(phone ? '.selection-quote-phone' : '.selection-quote');
            await ready(quote);
            if (phase !== 'quote') {
              await page.evaluate(() => document.fonts.ready.then(() => {}));
              if (phone) await quote.tap();
              else await page.keyboard.press('Control+Shift+E');
              const peek = role('dialog', `“${answerText}”`);
              const note = peek.getByLabel('Note for this chip', {exact: true});
              await ready(note);
              await ready(peek.locator('.chip-peek-body').getByText(answerText, {exact: true}));
              const chips = page.locator('.chat-message-editor-owner:not([hidden], [inert]) .composer-chip:visible');
              await ready(chips.filter({has: button(`“${answerText}”`)}));
              if (phone) {
                assert.equal(await chips.count(), 1, 'the active phone composer has one quote chip');
              }
              await note.fill('Is this still true?');
              if (phase === 'quote-draft') await button('Done').tap();
            }
          } else {
            if (phase.startsWith('terminal') || phase === 'sent') {
              await surface('Terminal', false);
              // The terminal starts by itself when shown.
              const terminal = page.locator('.kanto-terminal');
              const input = terminal.locator('.kanto-terminal-input');
              const rows = terminal.locator('.kanto-terminal-row');
              const command = "printf 'Research\\nNotes\\nSummary\\n'";
              await act('type the three-line command', async () => {
                const enabled = input.and(page.locator(':enabled'));
                const failed = terminal.getByRole('status').filter({hasText: /^Failed$/});
                try {
                  await enabled.or(failed).first().waitFor({state: 'visible'});
                  if (await failed.isVisible()) {
                    // Decode the real daemon's status before closing the page.
                    const detail = await session.terminalFailure || "Couldn't start the supervised terminal.";
                    if (noSupervision) throw new ScreenSkipped(`terminal supervision is unavailable here (${noSupervision}); the daemon said: ${detail}`);
                    throw new Error(detail);
                  }
                } catch (error) {
                  if (error instanceof ScreenSkipped) throw error;
                  const statuses = await terminal.getByRole('status').allTextContents();
                  console.error('Terminal status:', JSON.stringify(statuses));
                  throw error;
                }
                await enabled.fill(command);
                await rows.filter({hasText: command}).waitFor({state: 'visible'});
              });
              await act('run the three-line command', () => input.press('Enter'));
              const first = rows.filter({hasText: /^Research\s*$/});
              const last = rows.filter({hasText: /^Summary\s*$/});
              try { await ready(last); }
              catch (error) {
                console.error('Terminal rows:', JSON.stringify((await rows.allTextContents()).map(row => row.trimEnd()).filter(Boolean)));
                throw error;
              }
              await terminal.locator('.kanto-terminal-grid').focus();
              await act('select terminal output', async () => await select(first, last));
              const pill = terminal.locator('.selection-terminal');
              await ready(pill);
              if (phase !== 'terminal') {
                await click(pill);
                await ready(page.locator('.composer-chip').filter({hasText: 'Terminal · 3 lines'}));
              }
            }
            if (phase.startsWith('editor') || phase === 'sent') {
              if (phase === 'sent') {
                await click(page.locator('.kanto-workbench-tab-close').last());
              }
              await surface('Editor', false);
              await click(button('Go to file'));
              const quick = role('combobox', 'Go to file');
              await act('open notes.txt', async () => { await quick.fill('notes.txt'); await quick.press('Enter'); });
              const receiver = page.locator('.kanto-editor-input-receiver');
              await ready(receiver);
              await receiver.press('Control+A');
              const pill = page.locator('.editor-selection-action');
              await ready(pill);
              if (phase === 'editor-chip') {
                await page.locator('.kanto-editor-source-line').first().click({button: 'right'});
                await click(page.locator('.editor-selection-menu'));
                await ready(page.locator('.composer-chip').filter({hasText: 'notes.txt · L1'}));
              } else if (phase === 'sent') {
                await receiver.press('Control+Shift+E');
                await ready(page.locator('.composer-chip').filter({hasText: 'notes.txt · L1'}));
                await composer.press('End');
                await composer.pressSequentially('Why is this check here?');
                await click(button('Send message'));
                const bubble = page.locator('.sent-bubble').last();
                await ready(bubble.getByText('Why is this check here?', {exact: true}));
                await ready(bubble.getByText('Terminal', {exact: true}));
                await ready(bubble.getByText('notes.txt · L1', {exact: true}));
              }
            }
          }
        } else if (screen.view === 'sent-chips') {
          // Use the seeded project's chat so admission has the same workspace as
          // the other mention recipes.
          await openChat(chat, phone);
          const editor = role('textbox', 'Message Kanto Bot');
          await act('enter a quoted passage and follow-up', () => editor.fill(
            `> **Quote** — Is this still true?\n> ${answerText}\n\nExplain this part of [\`research/pipeline.py\`#L12-20] with **\`@Reviewer\`**.`));
          await click(button('Send message'));
          const bubble = page.locator('[data-message-role=user] .sent-bubble').last();
          await ready(bubble.locator('.sent-context-quote')
            .getByText(answerText, {exact: true}));
          await ready(bubble.locator('.sent-mark').filter({hasText: 'research/pipeline.py'}));
          await ready(bubble.locator('.sent-mark').filter({hasText: 'Reviewer'}));
          await ready(page.getByText('I got both mentions.', {exact: true}));
          await act('finish the reply', () => button('Stop generating').waitFor({state: 'hidden', timeout: 30000}));
        } else if (['mention', 'paste'].includes(screen.view)) {
          // Use a fresh draft for each scroll position so Undo doesn't reuse
          // the chip identities from another capture.
          const draftChat = screen.scroll ? await ok('/api/app/chat/create', {title: 'Check the research pipeline'}) : chat;
          if (screen.scroll) {
            await ok('/api/projects/open', {target: {Registered: project.selection.directory.id}, chat_id: draftChat});
          }
          if (screen.scroll) {
            // These recipes exercise draft scrolling, not the send control.
            // Seed the background turn through real admission before using the
            // small viewport to drive the mention/paste interactions.
            const started = await ok('/api/v2/agent/run/start', {request: {
              chat_id: draftChat, prompt: 'Review the chat screen with a subagent.', access_scope: 'read_only',
              agent_id: main.id, preferred_provider_id: 'custom', preferred_model_id: modelId,
            }});
            assert(started.run_id, JSON.stringify(started));
          }
          await openChat(draftChat, false);
          if (screen.scroll) {
            await act('wait for the completed background turn', () =>
              page.getByText(answerText, {exact: true}).waitFor({state: 'visible', timeout: 30000}));
            await button('Stop generating').waitFor({state: 'detached', timeout: 30000});
          }
          const editor = role('textbox', 'Message Kanto Bot');
          await editor.fill('');
          const list = role('listbox', 'Mention a file or agent');
          const file = list.getByRole('option').filter({has: page.locator('.mention-name').filter({hasText: /^pipeline\.py$/})}).filter({has: page.locator('.mention-dir').filter({hasText: /^research$/})});
          const draft = screen.short ? [
            'Review the research pipeline.',
            'Have another agent check the data assumptions and one verify the regression tests.',
            'Keep the changes small.',
            '',
          ].join('\n').repeat(4) : '';
          const tail = '\nCheck the sample sizes.\nKeep the notes beside the code.\nRun the regression tests.\nCompare the results.\nKeep the changes small.';
          const mention = ['files', 'shortcuts'].includes(screen.phase) ? '@pipe' : '@pipe#12-20';
          await act('type a mention', async () => {
            await editor.fill(`${draft}Look at `);
            await editor.press('End');
            await editor.pressSequentially(mention);
          });
          await ready(file);
          if (screen.phase === 'shortcuts') {
            await editor.press('ArrowDown');
            await ready(list.getByRole('option', {selected: true}));
            await editor.press('Escape');
            await list.waitFor({state: 'hidden'});
            await editor.press('Backspace');
            await editor.press('e');
            await ready(file);
          }
          if (screen.phase === 'short') {
            await click(file);
            const caret = (await editor.inputValue()).length;
            await page.keyboard.insertText(tail);
            await editor.evaluate((field, at) => field.setSelectionRange(at, at), caret);
            await act('show another file mention', () => editor.pressSequentially('and check @pipe#12-20'));
            await ready(file);
          }
          if (['agent', 'chips'].includes(screen.phase) || screen.view === 'paste') {
            await click(file);
            await ready(page.locator('.composer-chip').filter({hasText: 'research/pipeline.py'}));
            if (screen.phase === 'chips') {
              await act('remove the whole file chip with Backspace', () => editor.press('Backspace'));
              await act('confirm chip removal', () => page.waitForFunction(() =>
                document.activeElement.value === 'Look at ' && !document.querySelector('.composer-chip')));
              await act('restore the file chip with Undo', () => editor.press('Control+z'));
              await ready(page.locator('.composer-chip').filter({hasText: 'research/pipeline.py'}));
              await editor.press('End');
            }
            await act('type an agent mention', () => editor.pressSequentially('and ask @Re'));
            const agent = list.getByRole('option', {name: 'Reviewer Subagent', exact: true});
            await ready(agent);
            await act('the agent row is its name only: no @, letter tile or icon', async () => {
              assert.equal(await agent.locator('.mention-avatar, .mention-at, svg, img').count(), 0);
              assert.equal((await agent.locator('.mention-name').textContent()).trim(), 'Reviewer');
            });
            if (screen.phase === 'chips' || screen.view === 'paste') {
              await click(agent);
              await act('continue after the agent chip', () => editor.pressSequentially('to check it.'));
              await ready(page.locator('.composer-chip').filter({hasText: 'Reviewer'}));
            }
          }
          if (screen.view === 'paste') {
            const paste = async text => {
              await page.evaluate(text => navigator.clipboard.writeText(text), text);
              await editor.press('Control+v');
            };
            await context.grantPermissions(['clipboard-read', 'clipboard-write']);
            await act('paste a short line', () => paste(' Short text.'));
            assert((await editor.inputValue()).endsWith('to check it. Short text.'));
            await editor.press('Control+z');
            const output = Array.from({length: 42}, (_, i) =>
              `tests/test_pipeline.py::test_window_${i} PASSED [ ${Math.floor(i * 100 / 42)}%]`).join('\n');
            const pill = button('Pasted · 42 lines');
            const peek = role('dialog', 'Pasted · 42 lines');
            await act('paste 42 lines', () => paste(output));
            await ready(pill);
            if (screen.phase === 'peek') {
              if (screen.short) await page.keyboard.insertText(tail);
              await click(pill);
              await ready(peek);
            } else if (screen.phase === 'backspace') {
              await editor.press('Backspace');
              await act('remove the whole paste chip', () => pill.waitFor({state: 'detached'}));
              assert((await editor.inputValue()).endsWith('to check it. '));
            } else if (screen.phase === 'recall') {
              const sentDraft = await editor.inputValue();
              const replies = page.getByText('I got both mentions.', {exact: true});
              const nextReply = replies.nth(await replies.count());
              await click(button('Send message'));
              await ready(nextReply);
              await button('Stop generating').waitFor({state: 'detached', timeout: 30000});
              await editor.press('ArrowUp');
              await ready(pill);
              await editor.press('ArrowUp');
              assert.equal(await editor.inputValue(), 'Review the chat screen with a subagent.');
              await editor.press('ArrowDown');
              await ready(pill);
              await editor.press('ArrowDown');
              assert.equal(await editor.inputValue(), '');
              await editor.press('ArrowUp');
              await ready(pill);
              // The New divider marks the opening boundary for this visit even
              // after acknowledging it. Recall must work with either boundary.
              assert.equal(await editor.inputValue(), sentDraft);
            }
          }
          if (screen.scroll) {
            await act('scroll the chip draft', () => editor.evaluate((field, fraction) => {
              const max = field.scrollHeight - field.clientHeight;
              if (max <= 0) throw new Error('The draft should scroll.');
              const style = getComputedStyle(field);
              const line = parseFloat(style.lineHeight);
              const top = parseFloat(style.paddingTop);
              // Keep the middle capture near halfway, at the start of a line.
              field.scrollTop = fraction === 1 ? max : top + Math.round((max * fraction - top) / line) * line;
            }, screen.scroll));
            await act('move the chip layer with the draft', () => page.waitForFunction(() => {
              const field = document.querySelector('.chat-message-editor-owner:not([hidden]) textarea');
              const layer = field?.parentElement.querySelector('.composer-chip-layer');
              return field?.scrollTop > 0 && -parseFloat(layer?.style.getPropertyValue('--chip-scroll-offset')) === field.scrollTop;
            }));
          }
        } else if (screen.view === 'bot-page') {
          const older = await ok('/api/app/chat/create', {title: 'Previous sources'});
          const newest = await ok('/api/app/chat/create', {title: 'Weekly sources refresh'});
          const group = await ok('/api/app/chat/create', {title: 'Compare sources together'});
          const other = await ok('/api/bots/create', {draft: {
            name: 'Reader', avatar_seed: 'capture-reader', agent_id: main.id, provider: 'custom', model: modelId,
          }});
          for (const id of [older, newest, group]) await ok('/api/chats/bots/add', {chat_id: id, bot_id: bot.id});
          await ok('/api/chats/bots/add', {chat_id: group, bot_id: other.id});
          const paused = screen.step === 'paused' || screen.step === 'marked';
          // Tapping a bot opens its newest own chat (mock openBot); the chat's header opens its page.
          const newestOpen = () => ready(page.locator('#chat-heading').getByText('Weekly sources refresh', {exact: true}));
          if (paused) {
            await app();
            await click(button('Open navigation'));
            await click(role('tab', 'Bots'));
            await click(button('Open Helper'));
            await newestOpen();
            await ready(role('textbox', 'Message Kanto Bot').and(
              page.locator('[aria-busy="false"] textarea:not([readonly], [inert] *)')));
            await role('textbox', 'Message Kanto Bot').fill('Review the weekly sources.');
            await click(button('Send message'));
            const review = role('region', 'Conversation').locator('[data-answer-text]');
            await ready(review.getByText('The review is finished.', {exact: true}));
            await button('Stop generating').waitFor({state: 'detached'});
            await page.route('**/api/attention/list', route => route.fulfill({json: {count: 1, copy_count: 0, rows: [{
              event_id: 'bot-ask:capture-review', bot_id: bot.id, project_id: null, chat_id: newest,
              since: Math.floor(Date.now() / 1000), seen: false,
              kind: {kind: 'bot_ask', ask_id: 'capture-review', run_id: 'capture-review-run',
                bot_name: bot.name, scope: 'commands', action: 'Run a command', command: 'git status'},
            }]}}));
          }
          await app();
          await click(button('Open navigation'));
          await click(role('tab', 'Bots'));
          // A bot that waits on you says so in its name, as in the mock: "Open Helper, needs you".
          const helperRow = page.getByRole('button', {name: /^Open Helper(, .*)?$/});
          await ready(helperRow);
          // A bot that waits on you says so on its row: "Open Helper, needs you".
          if (paused) await ready(page.getByRole('button', {name: /^Open Helper, needs you/}));
          if (screen.step !== 'bots' && screen.step !== 'paused') {
            await click(helperRow);
            await role('tab', 'Bots').waitFor({state: 'hidden'});
            await newestOpen();
            if (screen.step === 'edit') {
              await click(button("Open Helper's page"));
              await ready(role('region', 'Helper').getByLabel('Name', {exact: true}));
            }
          }
        } else if (screen.view === 'sidebar') {
          const checkDropTargets = screen.dropTargets;
          if (screen.title === 'Projects') {
            for (const title of ['Compare the samples', 'Check the sources', 'Plan the next review']) {
              const id = await ok('/api/app/chat/create', {title});
              await ok('/api/projects/open', {target: {Saved: project.selection.record.id}, chat_id: id});
            }
            const secondFolder = projectFolder + '-archive';
            await mkdir(secondFolder, {recursive: true});
            await ok('/api/projects/open', {target: {Create: {title: 'Archive', path: secondFolder}}, chat_id: null});
          }
          const matrix = screen.rowStatus
            ? await seedSidebarMatrix(page, ok, main, screen.title === 'Bots')
            : null;
          await app();
          if (phone) await click(button('Open navigation'));
          await click(role('tab', screen.title));
          if (matrix) {
            const working = matrix.find(row => row.glyph === 'working');
            const sidebar = role('region', 'Chats');
            const chatRow = id => sidebar.locator(`[data-chat-id="${id}"]`).first();
            const tabIds = new Map();
            const tabs = role('tablist', 'Chat tabs');
            if (screen.tabStatus) {
              // Establish the parked tabs before starting the held run, so
              // navigation doesn't interrupt observation of its first event.
              for (const row of matrix) {
                await click(chatRow(row.id));
                const tab = tabs.locator(`[role="tab"][title="${row.title}"]`);
                await ready(tab);
                const id = await tab.getAttribute('id');
                assert(id);
                tabIds.set(row.id, id);
              }
              // A hovered desktop row trades its status for the options button, as in
              // the mock; park the pointer so the last clicked row shows its status.
              await act('move pointer off the chat rows', () => page.mouse.move(0, 0));
            }
            const started = await ok('/api/v2/agent/run/start', {request: {
              chat_id: working.id, prompt: sidebarPrompt, access_scope: 'read_only',
              agent_id: main.id, preferred_provider_id: 'custom', preferred_model_id: modelId,
            }});
            assert(started.run_id, JSON.stringify(started));
            cancelSidebarRun = () => ok('/api/agent/run/cancel', {run_id: started.run_id});
            for (const row of matrix) {
              const target = screen.title === 'Bots' ? role('group', row.bot.name) : chatRow(row.id).locator('..');
              await act(`show ${row.title} in the sidebar`, async () => {
                try {
                  await (screen.title === 'Bots' ? verifyBotStatus(target, row.glyph) : verifyStatus(target, row.glyph));
                } catch (error) {
                  // Say what the row showed instead, for the next round.
                  console.error(`Capture status: ${screen.name} ${row.title}: ${await describeRow(target)}`);
                  throw error;
                }
              });
            }
            if (screen.title === 'Bots') {
              // What a bot does on its own never moves its row; only the two that need you glow.
              await act('only the bots that need you glow', async () => {
                const glowing = await page.locator('.sidebar-bot-row:has(:is(.sidebar-bot-needs, .phone-bot-needs))')
                  .evaluateAll(rows => rows.map(row => row.getAttribute('aria-label')).sort());
                assert.deepEqual(glowing, ['Bot ask bot', 'Question bot']);
              });
            }
            if (screen.phoneStatus && screen.title === 'Chats') {
              await act('phone chat rows show their state without a timestamp', async () => {
                const row = chatRow(matrix.find(row => row.glyph === 'working').id).locator('..');
                assert.equal(await row.locator('time').count(), 0);
                await page.getByRole('tablist', {name: 'Chat tabs'}).waitFor({state: 'hidden'});
              });
            }
            if (screen.tabStatus) {
              // Tabs are titles only: a working chat's tab carries the moving gloss, nothing else is marked.
              for (const row of matrix) {
                const tab = tabs.locator(`[id="${tabIds.get(row.id)}"]`).locator('..');
                await act(`show ${row.title} in the tab strip`, async () => {
                  await tab.locator('.chat-app-tab-gloss').first().waitFor({state: row.glyph === 'working' ? 'attached' : 'detached'});
                  assert.equal(await tab.locator('.row-mark, .k-spinner, .row-failed, svg:not(.chat-app-tab-close svg, .chat-app-tab-mark svg)').count(), 0);
                });
              }
            }
          } else {
            await ready(screen.title === 'Bots' ? button('Open Helper') : screen.title === 'Projects'
              ? button(projectTitle) : role('region', 'Chats').locator(`[data-chat-id="${looseChat}"]`).first());
          }
          if (screen.title === 'Projects' && !screen.open) {
            assert.equal(await page.getByText('Find a project', {exact: true}).count(), 0);
            if (phone) {
              await click(button('Open search'));
              const search = role('searchbox', 'Search chat');
              await act('search for a project from the phone drawer', () => search.fill(projectTitle));
              await ready(button(projectTitle));
              await click(button(projectTitle));
              await ready(heading(projectTitle, 2));
              await click(button('Back to navigation'));
              assert.equal(await search.inputValue(), projectTitle);
              await click(button('Close search'));
            } else {
              await click(role('navigation', 'Primary navigation').getByRole('button', {name: /^Search\b/}));
              const search = role('combobox', 'Search chat');
              await act('find a project in main Search', () => search.fill(projectTitle));
              await ready(role('option', `Select project ${projectTitle}`));
              await act('close Search', async () => {
                await search.press('Escape');
                await role('dialog', 'Search chat').waitFor({state: 'hidden'});
              });
              await act('only the unshifted shortcut opens Search', async () => {
                await role('tab', 'Projects').focus();
                await page.keyboard.press('Control+Shift+KeyF');
                await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
                assert.equal(await search.isVisible(), false, 'Ctrl+Shift+F must not open Search');
                await page.keyboard.press('Control+KeyF');
                await ready(search);
                await search.press('Escape');
                await role('dialog', 'Search chat').waitFor({state: 'hidden'});
              });
            }
            await ready(button(projectTitle));
          }
          if (phone && ['Projects', 'Chats'].includes(screen.title) && !matrix) {
            // A completed unseen chat keeps its dot until read; it isn't a busy indicator.
            const drawer = page.locator('#mobile-navigation-drawer');
            await act('phone navigation has loaded and no run is working', async () => {
              await drawer.getByRole('status', {name: 'Loading navigation'}).waitFor({state: 'hidden'});
              await drawer.locator('.k-spinner').first().waitFor({state: 'hidden'});
            });
          }
          if (screen.allChats) {
            // The Chats tab ends with Show all: every chat on its own page.
            await click(role('region', 'Chats').getByRole('button', {name: 'Show all', exact: true}));
            await ready(heading('All chats', 2));
            await ready(role('region', 'All chats').locator(`[data-chat-id="${looseChat}"]`).first());
          }
          if (screen.renameFailure) {
            const row = role('region', 'Chats').locator(`[data-chat-id="${looseChat}"]`).first();
            await page.route('**/api/conversations/edit', route => route.fulfill({status: 503, json: {}}));
            await act('open chat options', () => row.click({button: 'right'}));
            await click(role('dialog', 'Chat options').getByRole('button', {name: 'Rename', exact: true}));
            const editor = role('dialog', 'Rename chat');
            const name = editor.getByRole('textbox', {name: 'Chat name', exact: true});
            await act('change chat name', () => name.fill('Review the notes'));
            await act('finish fonts before renaming', () => page.evaluate(() => document.fonts.ready.then(() => {})));
            await click(editor.getByRole('button', {name: 'Save name', exact: true}));
            await ready(notice(/^Couldn't rename the chat\.$/));
          }
          if (checkDropTargets) {
            const nav = role('navigation', 'Primary navigation');
            assert.equal(await nav.locator('.sidebar-unfile').count(), 0, 'the Projects list offers no Unfile drop target');
            assert.equal(await nav.getByText('Drop here', {exact: true}).count(), 0);
            await ready(role('group', `Project ${projectTitle}`).locator('.project-drop > [type="button"]'));
          }
          if (screen.title === 'Projects') {
            const footer = phone ? page.locator('.phone-drawer-actions') : page.locator('.sidebar-footer');
            const order = await footer.getByRole('button').evaluateAll(buttons =>
              buttons.map(item => item.getAttribute('aria-label') || item.title));
            if (phone) {
              // Phone drawer (mock dabbace): the desktop footer at touch size, two stacked
              // nav rows, a bordered search field.
              assert.match(order[0], /^Machine:/);
              assert.deepEqual(order.slice(1), ['Dashboard', 'Usage', 'Settings']);
              assert.equal(await footer.getByText('Offline', {exact: true}).count(), 0);
              assert.equal(await footer.evaluate(el => getComputedStyle(el).borderTopWidth), '0px');
              const tools = await footer.locator('button.phone-tool').evaluateAll(buttons =>
                buttons.map(item => [Math.round(item.getBoundingClientRect().width), Math.round(item.getBoundingClientRect().height)]));
              assert.deepEqual(tools, [[44, 44], [44, 44], [44, 44]]);
              const rows = await page.locator('.mobile-drawer .mobile-sidebar-nav .nav-row').evaluateAll(items =>
                items.map(item => { const box = item.getBoundingClientRect(); return [Math.round(box.x), Math.round(box.y), Math.round(box.width), Math.round(box.height)]; }));
              assert.equal(rows.length, 2);
              assert.equal(rows[0][0], rows[1][0], 'New chat and Scheduled share a left edge');
              assert(rows[1][1] >= rows[0][1] + rows[0][3], 'Scheduled sits under New chat');
              assert.equal(rows[0][2], rows[1][2]);
              assert.deepEqual([rows[0][3], rows[1][3]], [44, 44]);
              assert.equal(await page.locator('.mobile-drawer .mobile-search-bar').evaluate(el => getComputedStyle(el).borderTopWidth), '1px');
            } else {
              assert.match(order[0], /^Machine:/);
              assert.deepEqual(order.slice(1), ['Dashboard', 'Usage', 'Settings']);
              assert.equal(await footer.getByText('Dashboard', {exact: true}).count(), 0);
              assert.equal(await footer.locator('.sidebar-bot-needs').count(), 0);
              assert.equal(await footer.evaluate(el => getComputedStyle(el).borderTopWidth), '0px');
              const machine = footer.locator('.sidebar-machine');
              await ready(machine.locator('.ellipsis'));
              assert.match(await machine.innerText(), /\S/);
              assert.equal(await machine.locator('svg').count(), 2);
              const tools = await footer.locator('button.sidebar-tool').evaluateAll(buttons =>
                buttons.map(item => [Math.round(item.getBoundingClientRect().width), Math.round(item.getBoundingClientRect().height)]));
              assert.deepEqual(tools, [[32, 32], [32, 32], [32, 32]]);
              const {width, height} = await machine.boundingBox();
              assert.equal(Math.round(height), 34);
              assert(width > height, 'machine switcher fills the space left by the icon buttons');
              assert.equal(await machine.evaluate(el => getComputedStyle(el).borderRadius), '9px');
              await click(machine);
              const picker = role('menu', 'Machines');
              await ready(picker);
              await picker.press('Escape');
              await picker.waitFor({state: 'detached'});
            }
            const branch = role('group', 'Project ' + projectTitle);
            const archive = role('group', 'Project Archive');
            await ready(archive.getByRole('button', {name: 'Archive', exact: true}));
            if (await archive.getByRole('button', {name: 'Archive', exact: true}).getAttribute('aria-expanded') === 'true') {
              await click(archive.getByRole('button', {name: 'Archive', exact: true}));
            }
            assert.equal(await archive.locator('.project-count').count(), 0);
            if (phone) assert.equal(await page.locator('.mobile-drawer .row-options').count(), 0);
            const folder = branch.locator('button.project-branch-heading');
            if (await folder.getAttribute('aria-expanded') === 'false') await click(folder);
            const all = branch.getByRole('button', {name: 'Show all 4', exact: true});
            await ready(all);
            // The first three chats, plus the open one when it sits further down.
            const rows = branch.locator('.chat-row.nested:not(.more-row)');
            const shown = await rows.count();
            assert(shown === 3 || (shown === 4 && await rows.last().locator('.chat-link[aria-current="page"]').count() === 1),
              `a folded-open project previews three chats, not ${shown}`);
            const height = (await rows.first().boundingBox()).height;
            assert.equal(Math.round(height), phone ? 44 : 32);
            assert.equal(await rows.locator('.chat-link > svg').count(), 0, 'chat rows have no icons');
            await click(folder);
            // Hover and focus both swap the count for the + button, as in the mock.
            await act('move the pointer and focus off the folded project', async () => {
              await page.mouse.move(0, 0);
              await folder.evaluate(el => el.blur());
            });
            await ready(branch.locator('.project-count').filter({hasText: /^4$/}));
            await click(folder);
            await ready(all);
            if (screen.open) await click(all);
          }
          if (checkDropTargets) {
            // Show all grows the project's list in place; there is no separate project page.
            const branch = role('group', `Project ${projectTitle}`);
            const chats = branch.getByRole('group', {name: `Chats in ${projectTitle}`, exact: true});
            await ready(chats.locator(`[data-chat-id="${chat}"]`));
            await ready(branch.getByRole('button', {name: 'Show less', exact: true}));
            assert.equal(await chats.locator('.chat-link').count(), 4);
            assert.equal(await page.locator('.sidebar-project-page, .sidebar-crumb, .sidebar-unfile').count(), 0);
          }
          if (screen.hover) await act('hover Helper', () => button('Open Helper').hover());
        } else if (screen.view === 'browser' || screen.view === 'tools' || screen.view === 'more') {
          browserPaint = await browserPane(phone, !phone || !!screen.recent);
          if (screen.scrollSequence) {
            // Record the pane while the wheel turns over striped pages: a long one, a sticky
            // header, the page's end, a modal that turns scrolling off and a page that
            // cancels the wheel itself. scripts/scroll-sequence.py checks every frame.
            const pane = browserPaint.pane;
            for (const mode of ['long', 'sticky', 'bottom', 'lock', 'cancel']) {
              const url = `${local}/scroll?${mode}`;
              const address = role('textbox', 'Search or enter address');
              await act('fill Browser address', () => address.fill(url));
              await act('submit Browser address', () => address.press('Enter'));
              await act(`ready striped page ${mode}`, () => page.waitForFunction(url => {
                const address = document.querySelector('input[aria-label="Search or enter address"]');
                const surface = document.querySelector('[aria-label="Browser page"]');
                return address?.value === url && surface?.getAttribute('aria-busy') === 'false';
              }, url, {timeout: 20000}));
              await page.waitForTimeout(2500);
              const directory = `${output}/${screen.layout}/${screen.name}-${mode}-scroll-frames`;
              await mkdir(directory, {recursive: true});
              const frames = [];
              const wheels = [];
              await act(`record the scrolled pane ${mode}`, async () => {
                const cdp = await context.newCDPSession(page);
                cdp.on('Page.screencastFrame', ({data, metadata, sessionId}) => {
                  frames.push({data, t: metadata.timestamp});
                  cdp.send('Page.screencastFrameAck', {sessionId}).catch(() => {});
                });
                await cdp.send('Page.startScreencast', {format: 'png', everyNthFrame: 1});
                await page.mouse.move(pane.x + pane.width * 0.75, pane.y + pane.height / 2);
                await page.waitForTimeout(400);
                for (const [dy, count] of [[1, 6], [-1, 4]]) {
                  for (let i = 0; i < count; i++) {
                    const sent = Date.now() / 1000;
                    await page.mouse.wheel(0, dy * 100);
                    // Stamped once the browser has the turn, as the app sees it.
                    wheels.push({sent, t: Date.now() / 1000, dy});
                    await page.waitForTimeout(80);
                  }
                  await page.waitForTimeout(1200);
                }
                await cdp.send('Page.stopScreencast');
                await cdp.detach();
              });
              // Chromium's wheel gives pixel deltas, which the app forwards without predicting.
              const meta = {source: 'Chromium screencast', x: Math.round(pane.x + pane.width * 0.1),
                top: Math.ceil(pane.y), height: Math.floor(pane.height), page: mode, predicts: false,
                frames: [], wheels};
              for (const [index, frame] of frames.entries()) {
                const file = String(index + 1).padStart(4, '0') + '.png';
                await writeFile(`${directory}/${file}`, Buffer.from(frame.data, 'base64'));
                meta.frames.push({file, t: frame.t});
              }
              await writeFile(`${directory}/meta.json`, JSON.stringify(meta));
              console.log('Browser scroll frames:', screen.name, mode, frames.length);
            }
            // The striped page has no light edges or text for the saved-PNG paint check.
            browserPaint = {...browserPaint, pane: undefined};
          }
          if (screen.recent) {
            await act('ready saved local visit', () => page.waitForFunction(
              url => localStorage.getItem('kanto.browser-recent')?.includes(url), `${local}/page`));
            // Open a blank browser tab from the currently owned page. Reopening
            // an outer workspace tab may briefly show blank then reattach the page.
            await click(button('More'));
            await click(role('dialog', 'More').getByRole('button', {name: 'Page keyboard', exact: true}));
            await click(role('tablist', 'Browser tabs').getByRole('button', {name: 'New browser tab', exact: true}));
            const recent = role('list', 'Recent pages');
            const savedVisit = recent.getByRole('button').filter({
              has: page.getByText(`${local}/page`, {exact: true}),
            });
            await ready(savedVisit);
            assert.equal(await savedVisit.count(), 1, 'one recent visit for the fixture URL');
          }
          if (screen.view === 'tools') {
            await click(button('Tools, 1 open'));
            await ready(role('dialog', 'Tools'));
          }
          if (screen.view === 'more') {
            await click(button('More'));
            await ready(role('dialog', 'More'));
          }
        } else if (screen.view === 'subagent-bar') {
          barChat = await ok('/api/app/chat/create', {title: 'Compare the sources'});
          await openChat(barChat, phone);
          const editor = role('textbox', 'Message Kanto Bot');
          await act('send worker assignments', () => editor.fill(
            'Set up the subagent bar.' + (screen.mixed ? ' Three workers.' : '')
            + (screen.queueMessage ? ' Keep the main run active.' : '')));
          await click(button('Send message'));
          const toggle = page.locator('.agent-switch-toggle');
          const menu = role('group', 'Switch chat');
          const parentChat = () => menu.locator('.agent-parent');
          const worker = menu.getByRole('button', {
            name: screen.mixed ? /Researcher.*compare the sources/ : /Writer.*compare the sources/,
          });
          const active = screen.mixed ? '2 agents working' : screen.queueMessage ? 'Waiting on 1 agent' : '1 agent working';
          await ready(toggle.filter({hasText: active}));
          await ready(toggle.locator('.agent-lead-spin'));
          assert.equal(await toggle.locator('svg').count(), 0);
          if (screen.queueMessage) {
            await act('queue a message while the main run waits', async () => {
              await ready(button('Stop generating'));
              await ready(page.locator('.agent-switch-ghost').filter({hasText: 'Stop'}));
              const queued = 'Check the citations after the comparison.';
              await editor.fill(queued);
              await editor.press('Enter');
              const queue = page.locator('[aria-label="Queued messages"]');
              await ready(queue.getByText(queued, {exact: true}));
            });
          }
          if (screen.switches || screen.tapSwitch) {
            await click(toggle);
            await ready(worker);
            assert.equal(await parentChat().count(), 0, 'no parent row in the parent chat');
            assert.equal(await menu.locator('[data-current=true]').count(), 0);
            if (phone) {
              assert((await worker.boundingBox()).height >= 44);
              await worker.tap();
              await ready(editor);
              await toggle.tap();
              await ready(parentChat());
              assert.equal(await menu.locator('[data-current=true]').count(), 1);
              await parentChat().tap();
              await ready(toggle.filter({hasText: active}));
            } else {
              await act('Escape returns to the toggle', async () => {
                await worker.press('Escape');
                await menu.waitFor({state: 'detached'});
                assert.equal(await toggle.evaluate(node => node === document.activeElement), true);
              });
              await act('switch by keyboard without losing a draft', async () => {
                await editor.fill('Preserve this draft.');
                await editor.press('Control+x');
                await ready(page.locator('.agent-switch-keys.armed'));
                await editor.press('ArrowDown');
                await click(toggle);
                await ready(parentChat());
                assert.equal(await menu.locator('[data-current=true]').count(), 1);
                await click(parentChat());
                const readyEditor = editor.and(page.locator('[aria-busy="false"] textarea:not([readonly], [inert] *)'));
                await ready(readyEditor);
                assert.equal(await editor.inputValue(), 'Preserve this draft.');
                await editor.selectText();
                await editor.press('Control+x');
                assert.equal(await editor.inputValue(), '');
                assert.equal(await page.locator('.agent-switch-keys.armed').count(), 0);
              });
            }
          }
          if (screen.previousAgent) {
            await act('mark the finished notes summary as read', async () => {
              const deadline = performance.now() + 15000;
              while (performance.now() < deadline) {
                const {workers} = await ok('/api/agent/workers', {chat_id: barChat});
                const done = workers.find(item => item.depth === 1 && item.status === 'completed'
                  && item.assignment.includes('summarize the notes'));
                if (done) {
                  const [summary] = await ok('/api/app/chats', {chat_ids: [done.chat_id]});
                  if (summary?.last_message_id) {
                    const mark = await context.request.put(origin + '/api/chats/' + done.chat_id + '/read',
                      {headers, data: {through: summary.last_message_id}});
                    assert(mark.ok(), await mark.text());
                    return;
                  }
                }
                await new Promise(resolve => setTimeout(resolve, 100));
              }
              throw Error("Couldn't find the completed agent.");
            });
          }
          if (screen.openSwitcher) {
            await click(toggle);
            await ready(worker);
            if (screen.agentParent) {
              await click(worker);
              await click(toggle);
              await ready(parentChat().filter({hasText: 'Compare the sources'}));
              assert.equal(await menu.locator('[data-current=true]').count(), 1);
            }
            const expanded = page.locator('.agent-switch[data-expanded="true"]');
            await assertToken(expanded, 'backgroundColor', '--kanto-content');
            assert.equal(await menu.evaluate(el => getComputedStyle(el).paddingBottom), '8px');
            if (screen.previousAgent) {
              const history = menu.getByRole('button', {name: /^Previous\s*1$/});
              await ready(history);
              await act('the history link has no spacer and hides read workers', async () => {
                assert.equal(await history.evaluate(el => getComputedStyle(el).marginTop), '0px');
                await menu.getByRole('button', {name: /Writer.*summarize the notes/}).waitFor({state: 'detached'});
              });
            }
            const row = worker.locator('..');
            assert.equal(await row.locator('svg').count(), 0, 'worker state has no icon');
            const labels = await menu.locator('.agent-switch-role').evaluateAll(nodes => nodes.map(node => {
              const style = getComputedStyle(node);
              return [style.borderTopWidth, style.outlineStyle, style.boxShadow];
            }));
            assert(labels.length > 0 && labels.every(label =>
              label[0] === '0px' && label[1] === 'none' && label[2] === 'none'), 'picker roles are plain text');
            if (!phone) {
              await act('hover the live worker to replace elapsed time with Stop', async () => {
                await worker.hover();
                await page.waitForFunction(el => getComputedStyle(el.querySelector('.agent-stop')).opacity === '1'
                  && getComputedStyle(el.querySelector('.agent-when')).visibility === 'hidden', await row.elementHandle());
                await page.mouse.move(1, 1);
              });
            }
          }
          if (screen.name.startsWith('d-322-bar-open')) {
            await act('only the owned chat tab is open', async () => {
              const tabs = role('tablist', 'Chat tabs');
              const starter = tabs.locator('[role=tab][title="New chat"]');
              if (await starter.isVisible()) {
                await tabs.getByRole('button', {name: 'Close New chat tab; keep draft', exact: true}).click();
              }
              await starter.waitFor({state: 'hidden'});
            });
          }
        } else if (screen.view === 'subagents') {
          const workerChat = screen.empty
            ? await ok('/api/app/chat/create', {title: 'New conversation'}) : chat;
          await openChat(workerChat, phone);
          await surface('Subagents', phone);
          const panel = role('region', 'Subagent activity');
          await ready(panel);
          if (screen.empty) {
            await ready(panel.getByText('No subagents in this chat', {exact: true}));
          } else {
            const list = panel.locator('.kanto-subagent-list.agent-rows');
            const worker = list.locator('.agent-choice[data-working="false"]')
              .filter({hasText: 'Read the project notes'});
            // The workers list derives its task from recorded assignment data.
            await ready(worker);
            await act('subagent rows are the picker rows: one line, no tile, icon or state words', async () => {
              const row = worker.locator('button.agent-switch-row');
              assert.equal(await row.locator('.agent-switch-role').textContent(), 'Reviewer');
              const box = await row.boundingBox();
              assert.equal(Math.round(box.height), phone ? 44 : 32);
              assert.equal(await list.locator('svg, img, .agent-face, .bot-avatar').count(), 0);
              assert(!/Done|Completed|Working|›/.test(await list.innerText()), 'no state words or chevrons');
              assert.deepEqual(await list.locator('.agent-rows-label').allTextContents(), ['Previous1'],
                'finished agents sit under Previous with their count');
            });
          }
        } else if (screen.view === 'dashboard') {
          if (screen.schedules) {
            // One schedule due later today, so the Scheduled card has a row.
            const now = Math.floor(Date.now() / 1000);
            const id = '00000000-0000-4000-8000-000000000072';
            const nextAt = now + 3 * 3600;
            const schedule = {
              id, revision: 1, retired: false, next_at: nextAt, last: null, support_reason: null,
              definition: {
                name: 'Nightly review', prompt: 'Review the latest changes.', project_directory_id: null,
                bot_id: null, agent_id: null, paused: false, access_scope: 'read_only',
                selection: {kind: 'direct', provider_id: 'custom', account_id: account.id, model_id: modelId},
                timing: {kind: 'daily', timezone: 'UTC', hour: new Date(nextAt * 1000).getUTCHours(), minute: 0, ambiguous: 'earlier', gap: 'skip'},
                overlap: 'skip_while_active', missed: {kind: 'skip', grace_seconds: 60},
                limits: {model_attempts: 5, tool_calls: 20, parallel_workers: 2, elapsed_seconds: 600},
              },
            };
            await page.route('**/api/settings/schedules/list', route => route.fulfill({json: {schedules: [schedule], unavailable: [], next_after: null}}));
            await page.route('**/api/settings/schedules/upcoming', route => route.fulfill({json: [{id, name: 'Nightly review', bot_id: null, next_at: nextAt}]}));
          }
          if (screen.agentQuestion) {
            const questionChat = await ok('/api/app/chat/create', {title: 'Review the results'});
            await openChat(questionChat, phone);
            await act('ask about the sample', () => role('textbox', 'Message Kanto Bot').fill('Ask how to record the results. Pick a sample.'));
            await click(button('Send message'));
            await ready(page.getByRole('group', {name: / asks$/}));
          } else if (screen.stopFailure) {
            const waitingChat = await ok('/api/app/chat/create', {title: 'Review the project notes'});
            await openChat(waitingChat, false);
            holdReview = true;
            await act('start the review', () => role('textbox', 'Message Kanto Bot').fill('Wait for the review.'));
            await click(button('Send message'));
            await ready(button('Stop generating'));
            await page.route('**/api/agent/run/cancel', route => route.fulfill({status: 503, json: {}}));
          } else {
            await app();
          }
          if (screen.completedTimeline) await ready(role('textbox', 'Message Kanto Bot'));
          if (phone) await click(button('Open navigation'));
          if (!phone && screen.agentQuestion) {
            const dot = page.locator('.sidebar-dashboard > .sidebar-bot-needs');
            await ready(dot);
            await assertToken(dot, 'backgroundColor', '--accent');
            await ready(button('Dashboard, needs you'));
          }
          await click(phone ? page.locator('.phone-drawer-actions').getByRole('button', {name: /^Dashboard(?:, needs you)?$/})
            : page.locator('.sidebar-footer').getByRole('button', {name: /^Dashboard(?:, needs you)?$/}));
          await ready(heading('Dashboard'));
          // Both layouts list a saved reset under Upkeep; Use reset lives on Usage.
          if (screen.reset) await ready(page.locator(phone ? '.pd-upkeep' : '.dash-upkeep').filter({hasText: '1 saved reset'}).first());
          if (screen.agentQuestion) {
            const need = page.locator(phone ? '.pd-needs .need-row' : '.need-row').filter({hasText: main.name}).first();
            await ready(need);
            assert.equal(await need.locator('.agent-face, .mention-avatar, .bot-avatar').count(), 0, 'the agent is its name, no tile');
          }
          if (screen.emptyTimeline) await ready(page.getByText(/^Nothing has run yet\.?$/).first());
          if ((!phone && screen.completedTimeline) || screen.stopFailure) await ready(heading('Today', 2));
          if (screen.completedTimeline || (phone && screen.reset)) {
            await ready(page.locator(phone ? '.pd-done-row' : '.dash-row').filter({hasText: 'Review the chat screen'}).first());
          }
          if (screen.stopFailure) {
            await act('finish fonts before stopping', () => page.evaluate(() => document.fonts.ready.then(() => {})));
            // Stop takes the timer's place while the row is hovered.
            await act('hover the running row', () => page.locator('.dash-row').filter({has: page.locator('.dash-stop')}).first().hover());
            await click(page.locator('.dash-stop').first());
            await ready(notice(/^Couldn't stop the run\.$/));
          }
          if (screen.runSheet || screen.pinch) {
            const timeline = role('group', 'Timeline. Swipe to pan, pinch to zoom.');
            await ready(timeline);
            if (screen.runSheet) {
              await click(timeline.locator('button[aria-haspopup="dialog"]').first());
              await ready(page.locator('.pd-sheet-title'));
            } else {
              const box = await timeline.boundingBox();
              const cdp = await context.newCDPSession(page);
              const x = Math.round(box.x + box.width / 2), y = Math.round(box.y + box.height / 2);
              const send = (type, distance) => cdp.send('Input.dispatchTouchEvent', {type, touchPoints:
                distance ? [{x: x - distance, y, id: 1}, {x: x + distance, y, id: 2}] : []});
              await send('touchStart', 18);
              for (const distance of [30, 50, 80]) await send('touchMove', distance);
              await send('touchEnd', 0);
              await cdp.detach();
            }
          }
          if (screen.yesterday) {
            await click(button('Earlier day'));
            await ready(heading('Yesterday', 2));
            await ready(page.getByText(phone ? 'Nothing finished yesterday.' : 'Nothing finished yesterday', {exact: true}));
            assert.equal(await page.locator('.tl-now, .tl-now-tag, .tl-bar').count(), 0);
          }
        } else if (screen.view === 'retry-turn') {
          const failedChat = await ok('/api/app/chat/create', {title: 'A failed turn'});
          failRetryTurn = true;
          await openChat(failedChat, phone);
          await role('textbox', 'Message Kanto Bot').fill('Test a failed turn.');
          let releaseFailure;
          retryFailureGate = new Promise(resolve => { releaseFailure = resolve; });
          let streamedRun;
          try {
            const [subscription] = await Promise.all([
              page.waitForRequest(r => r.url().endsWith('/api/v3/agent/run/stream')),
              click(button('Send message')),
            ]);
            streamedRun = subscription.postDataJSON().run_id;
          } catch (error) {
            if (error.name === 'TimeoutError' && error.message.includes('waitForRequest')) await reportSend();
            throw error;
          } finally {
            // A failure completed before the view attaches will not have a live retry action.
            releaseFailure();
          }
          // The mock's failed line: an icon, "Failed", the reason, Retry (RunNotice.svelte).
          const card = role('region', 'Conversation').locator('.run-notice[data-type="failed"]');
          const retry = card.getByRole('button', {name: 'Retry', exact: true});
          const failure = card.locator('.run-notice-text');
          await ready(retry);
          assert.equal(await failure.count(), 1);
          assert.equal(await failure.innerText(), 'Failed');
          const retryBox = await retry.boundingBox();
          // The mock's run-notice action: 24px tall, 32px on the phone (RunNotice.svelte).
          assert.equal(retryBox.height, phone ? 32 : 24, 'Retry uses the compact ghost control');
          const glyph = await card.locator('.run-notice-icon svg').boundingBox();
          assert.deepEqual([glyph?.width, glyph?.height], [14, 14]);
          const request = '**/api/v3/agent/run/retry';
          if (screen.phase === 'pending' || screen.phase === 'refused') {
            let release;
            const held = new Promise(resolve => { release = resolve; });
            await page.route(request, async route => {
              if (screen.phase === 'pending') await held;
              await route.fulfill({status: 403, json: 'Capture refusal'});
            });
            try {
              await click(retry);
              if (screen.phase === 'pending') {
                await ready(retry.and(page.locator(':disabled[aria-busy="true"]')));
                assert.equal((await retry.boundingBox()).width, retryBox.width);
                await screenshot('allow');
              }
            } finally {
              release();
            }
            const toast = notice(/^Couldn't retry$/);
            await ready(toast);
            // Measure where the notice rests, not mid-way through its slide in.
            await toast.evaluate(el => Promise.all(el.getAnimations().map(a => a.finished)));
            const noticeBox = await toast.boundingBox();
            const {width: viewportWidth, height: viewportHeight} = page.viewportSize();
            assert(noticeBox && noticeBox.x >= 0 && noticeBox.y >= 0
              && noticeBox.x + noticeBox.width <= viewportWidth
              && noticeBox.y + noticeBox.height <= viewportHeight, 'the notice is inside the viewport');
            const composer = await page.locator('.composer-surface:visible, .composer-checkout:visible, .mobile-composer-wrap:visible').all();
            const input = await role('textbox', 'Message Kanto Bot').boundingBox();
            assert(input, 'the active composer is visible');
            const sent = await page.getByText('Test a failed turn.', {exact: true}).boundingBox();
            assert(sent, 'the sent message is visible');
            // The phone banner drops over the top of the chat like a notification.
            if (!phone) assert(noticeBox.y + noticeBox.height <= sent.y || sent.y + sent.height <= noticeBox.y
              || noticeBox.x >= sent.x + sent.width || noticeBox.x + noticeBox.width <= sent.x,
            'the toast clears the sent message');
            for (const box of [input, ...await Promise.all(composer.map(item => item.boundingBox()))]) {
              if (!box) continue;
              assert(noticeBox.y + noticeBox.height <= box.y || noticeBox.x >= box.x + box.width
                || noticeBox.x + noticeBox.width <= box.x, `the notice clears the composer and project strip: ${JSON.stringify({noticeBox, box})}`);
            }
            await ready(retry.and(page.locator(':enabled[aria-busy="false"]')));
            assert.equal(await failure.count(), 1);
          } else if (screen.phase === 'accepted') {
            failRetryTurn = false;
            // Read the real response before Chromium can discard the request
            // body on a run attachment change. The UI receives the same reply.
            let outcome;
            await page.route(request, async route => {
              const response = await route.fetch({maxRedirects: 0});
              if (response.ok()) outcome = await response.json();
              await route.fulfill({response});
            }, {times: 1});
            await click(retry);
            await retry.waitFor({state: 'detached'});
            assert(outcome, 'retry returned a successful receipt');
            assert.equal(outcome.status, 'accepted');
            assert.equal(outcome.receipt.request.source_run_id, streamedRun);
            assert.notEqual(outcome.receipt.run.run_id, streamedRun);
            await ready(page.getByText('The review is finished.', {exact: true}));
          }
        } else if (screen.view === 'leader-key') {
          await goto('/settings/shortcuts');
          const row = page.locator('[id="shortcut-app.leader"]');
          const edit = row.getByRole('button', {name: 'Edit Leader key', exact: true});
          await ready(row);
          await act('show the Leader key', () => row.scrollIntoViewIfNeeded());
          if (screen.phase !== 'row') {
            if (!phone) await act('reveal the Leader edit control', () => row.hover());
            await click(edit);
            const editor = role('dialog', 'Leader key');
            await ready(editor);
            if (screen.phase !== 'edit') {
              await click(editor.getByRole('button', {name: 'Ctrl+Space', exact: true}));
              const recorder = editor.getByRole('button', {name: 'Record shortcut', exact: true});
              await ready(recorder);
              await recorder.press('Control+Alt+J');
              await click(editor.getByRole('button', {name: 'Save', exact: true}));
              if (screen.phase === 'refused') {
                await ready(notice(/^Couldn't save shortcuts\.$/));
                await ready(editor);
              } else {
                await editor.waitFor({state: 'hidden'});
                await page.reload();
                await ready(row.getByText('Alt', {exact: true}));
                await row.scrollIntoViewIfNeeded();
                if (screen.phase === 'menu') {
                  await app();
                  const menu = page.locator(phone ? '.phone-leader-menu' : '.desktop-leader-menu');
                  await page.keyboard.press('Control+Space');
                  assert.equal(await menu.count(), 0);
                  await page.keyboard.press('Control+Alt+J');
                  await ready(menu.getByRole('heading', {name: 'General', exact: true}));
                  if (phone) {
                    assert.equal(Math.round((await menu.boundingBox()).width), page.viewportSize().width,
                      'the phone Leader sheet spans the viewport');
                  }
                }
              }
            }
          }
        } else if (screen.view === 'browser-profiles') {
          const phase = screen.phase;
          const rosterPath = '/api/browser/profiles';
          const changePath = rosterPath + '/change';
          const readRoster = async () => (await ok(rosterPath)).Ok;
          const changeProfiles = async (change, roster) => {
            const result = await ok(changePath, {request: {expected_revision: roster.revision, change}});
            assert(result.Ok, JSON.stringify(result));
            return result.Ok;
          };
          let roster = await readRoster();
          const initial = roster;
          let reading = roster.profiles.find(p => p.name === 'reading notes');
          if (!reading) {
            roster = await changeProfiles({action: 'create', name: 'reading notes'}, roster);
            reading = roster.profiles.find(p => p.name === 'reading notes');
          }
          resetBrowserProfiles = async () => {
            let latest = await readRoster();
            if (latest.agent_profile !== initial.agent_profile) {
              latest = await changeProfiles({action: 'set_agent', id: initial.agent_profile}, latest);
            }
            if (latest.default_profile !== initial.default_profile) {
              latest = await changeProfiles({action: 'set_default', id: initial.default_profile}, latest);
            }
            for (const profile of latest.profiles.filter(p => !initial.profiles.some(old => old.id === p.id))) {
              latest = await changeProfiles({action: 'delete', id: profile.id}, latest);
            }
          };
          await goto('/settings/browser');
          // Both layouts show the mock's sections; a profile opens as its own page.
          const profiles = role('region', 'Profiles');
          const agents = role('region', 'Agents');
          const profileButton = name => profiles.getByRole('button', {name, exact: true});
          const agentButton = agents.getByRole('button', {name: 'Agent profile', exact: true});
          const profileRow = name => profiles.locator('.sk-row-main').filter({
            has: page.locator('.sk-row-title').getByText(name, {exact: true}),
          });
          const readingRow = () => profileRow('Reading notes');
          await ready(readingRow());
          const route = phase.startsWith('grant') ? '**/api/browser/session/grant' : '**' + changePath;
          let release;
          if (phase.endsWith('-refused') || phase.endsWith('-pending')) {
            const held = new Promise(resolve => { release = resolve; });
            await page.route(route, async request => {
              if (phase.endsWith('-pending')) await held;
              // The operation was definitely refused by the browser service,
              // not lost at the HTTP boundary (an unconfirmed change).
              await request.fulfill({json: {Err: {kind: 'busy'}}});
            });
          }
          // Measure once page and sheet motion has finished; the spinner itself spins forever.
          const settledWidth = async locator => {
            await locator.evaluate(() => Promise.all(document.getAnimations()
              .filter(animation => animation.effect?.getComputedTiming().endTime !== Infinity)
              .map(animation => animation.finished.catch(() => {}))));
            return (await locator.boundingBox()).width;
          };
          const capturePending = async (locator, idleWidth) => {
            try {
              await ready(locator);
              if (idleWidth !== undefined) {
                const width = await settledWidth(locator);
                assert(Math.abs(width - idleWidth) <= 0.5, `pending width stays fixed: ${idleWidth} then ${width}`);
                await ready(locator.locator('.sk-busy-spinner'));
              }
              await screenshot();
            } finally {
              release();
            }
          };
          if (phase.startsWith('add')) {
            await click(profileButton('Add profile'));
            const detail = role('region', 'New profile');
            const nameField = detail.getByRole('textbox', {name: 'Name', exact: true});
            await ready(nameField);
            await act('name the new profile', () => nameField.fill('writing notes'));
            if (phase !== 'add-dialog') {
              const save = detail.locator('.sk-detail-foot').getByRole('button', {name: 'Add profile', exact: true});
              const idleWidth = await settledWidth(save);
              await click(save);
              if (phase === 'add-pending') {
                await capturePending(save.and(page.locator(':disabled[aria-busy="true"]')), idleWidth);
              }
              if (phase === 'add-refused' || phase === 'add-pending') {
                await ready(notice(/^Couldn't add profile$/));
              } else {
                await ready(profileRow('Writing notes'));
                assert((await readRoster()).profiles.some(p => p.name === 'writing notes'));
              }
            }
          } else if (phase.startsWith('default')) {
            await click(readingRow());
            const detail = role('region', 'Reading notes');
            // Default profile is a switch on the profile's page, as in the mock.
            const makeDefault = detail.getByRole('switch', {name: 'Default profile', exact: true});
            await ready(makeDefault);
            if (phase !== 'default-dialog') {
              assert.equal(await makeDefault.isChecked(), false, 'Reading notes starts as a second profile');
              await click(makeDefault);
              if (phase === 'default-pending') {
                await capturePending(makeDefault.and(page.locator(':disabled')));
              }
              if (phase === 'default-refused' || phase === 'default-pending') {
                await ready(notice(/^Couldn't change default profile$/));
              } else {
                await ready(makeDefault.and(page.locator(':checked:disabled')));
                // The switch can settle a moment before the roster read sees the change.
                await act('the roster records the new default', async () => {
                  for (let tries = 0; (await readRoster()).default_profile !== reading.id; tries++) {
                    assert(tries < 25, 'the default profile was saved');
                    await page.waitForTimeout(200);
                  }
                });
              }
            }
          } else if (phase.startsWith('grant')) {
            // The desktop row carries the control; the phone sets it on the profile's page.
            if (phone) await click(readingRow());
            const grant = page.locator('.browser-grant-control').filter({
              has: role('group', phone ? 'Agents can' : 'Agent access to Reading notes')
            });
            const readOnly = grant.getByRole('button', {name: 'Look', exact: true});
            await ready(readOnly);
            const idleWidth = await settledWidth(grant);
            await click(readOnly);
            if (phase === 'grant-pending') await capturePending(grant.and(page.locator('[aria-busy="true"]')), idleWidth);
            await ready(notice(/^Couldn't change agent access$/));
          } else if (phase.startsWith('agent')) {
            await click(agentButton);
            const choice = role('listbox', 'Agent profile').getByRole('option', {name: 'Reading notes', exact: true});
            await ready(choice);
            if (phase !== 'agent-picker') {
              await click(choice);
              if (phase === 'agent-pending') {
                await capturePending(agentButton.and(page.locator(':disabled')));
              }
              if (phase === 'agent-refused' || phase === 'agent-pending') {
                await ready(notice(/^Couldn't change agent profile$/));
              } else {
                await ready(agentButton.getByText('Reading notes', {exact: true}));
                assert.equal((await readRoster()).agent_profile, reading.id);
              }
            }
          }
        } else {
          await app();
          await ready(role('textbox', 'Message Kanto Bot'));
          if (screen.view === 'empty' && !phone && !screen.background) {
            await ready(page.locator('.kanto-wide-backdrop-art canvas[data-painted="true"]'));
          }
          if (screen.view === 'surface') {
            if (screen.menu) {
              await surface('Subagents', phone);
              await click(button('New tab'));
              await ready(role('menu', 'New tab').getByRole('menuitem').first());
            } else {
              await surface(null, phone);
            }
          }
          if (screen.view === 'project-picker') {
            await refreshProjectPreview();
            if (phone) {
              await openCheckoutChip(button('Choose project'));
              const choice = page.getByRole('menuitemradio').filter({
                has: page.getByText(projectTitle, {exact: true}),
              });
              await ready(choice.getByText(displayProjectFolder, {exact: true}));
            } else {
              // One pill, one panel: the projects on the left, Access on the right.
              await click(page.locator('.place-trigger'));
              const choice = role('dialog', 'Project and access').getByRole('option').filter({
                has: page.getByText(projectTitle, {exact: true}),
              });
              await ready(choice.getByText(displayProjectFolder, {exact: true}));
            }
          }
          if (screen.view === 'branch-picker') {
            const query = () => page.waitForResponse(response =>
              response.request().method() === 'POST' && response.url().endsWith('/api/projects/git/query')
              && response.request().postDataJSON()?.request?.query === 'Checkout');
            // The checkout row sits under a new chat's composer; a chat with messages hides it.
            const initial = query();
            await app();
            await ready(page.locator('.place-trigger').filter({hasText: projectTitle}));
            const observed = await initial;
            assert(observed.ok(), `live checkout query failed (HTTP ${observed.status()})`);
            const branch = button('Choose branch and worktree');
            await ready(branch.getByText('main', {exact: true}));
            const listing = query();
            await openCheckoutChip(branch, true);
            assert((await listing).ok(), 'the live checkout list loaded');
            const mainCheckout = role('menuitemradio', /Main checkout/);
            await ready(mainCheckout);
            await screenshot();
            await click(branch);
            const path = '**/api/projects/git/query';
            await page.route(path, route => route.fulfill({status: 503, json: {}}));
            const refused = page.waitForResponse(response => response.url().endsWith('/api/projects/git/query') && response.status() === 503);
            await click(branch);
            await act('the listing is refused', () => refused);
            // A failed read is a background problem: the picker keeps its fixed rows and says nothing.
            await ready(mainCheckout);
            await ready(role('menuitemradio', /Agent picks/));
            assert.equal(await page.locator('.kanto-toast, .kanto-notice-banner').count(), 0);
            assert.equal(await page.getByRole('alert').count(), 0);
            await page.unroute(path);
          }
          if (screen.view === 'model-picker') {
            if (phone) {
              await click(button('Message composer'));
              await click(button('Choose model'));
            } else {
              // The pill's model half opens the Model panel straight away.
              await click(role('button', /^Model: /));
            }
            const search = role('combobox', 'Search models');
            await ready(search);
            await ready(role('option', new RegExp(modelName)).first());
            if (phone) {
              await search.fill('Review');
              await ready(role('option', /Review.*Local models/i));
              await search.clear();
            }
          }
          if (screen.view === 'access') {
            if (phone) {
              await click(button('Choose access scope'));
              await ready(role('dialog', 'Access').getByRole('button', {name: /^Workspace write\b/}).filter({hasText: 'Edits this project'}));
            } else {
              await click(page.locator('.place-trigger'));
              // The Access column (group "Access") lists the levels; the pill says Write.
              const levels = role('dialog', 'Project and access').getByRole('listbox', {name: 'Access levels', exact: true});
              await ready(levels.getByRole('option', {name: /^Workspace write\b/}));
            }
          }
          if (screen.view === 'empty' && screen.draft) {
            await act('type a draft', () => role('textbox', 'Message Kanto Bot').fill(screen.draft));
            await ready(page.locator('.composer-send:enabled, .composer-blocked').first());
          }
          if (screen.view === 'empty' && screen.plusMenu) {
            // A click opens the system file picker; holding + (or its context menu) opens Saved files.
            const plus = page.locator('.composer-files .composer-add');
            await act('right-click +', () => plus.click({button: 'right'}));
            await ready(role('dialog', 'Saved files'));
          }
          if (screen.view === 'empty' && screen.runtimeMenu) {
            await click(role('button', /^Model: /));
            await ready(role('combobox', 'Search models'));
          }
          if (screen.background === 'custom') {
            await goto('/settings/appearance');
            await ready(heading('Appearance'));
            await act('choose background', () => page.getByLabel('Choose an image or GIF', {exact: true}).setInputFiles(
              new URL('../../frontends/graphical/shared/assets/backgrounds/red-fuji.webp', import.meta.url).pathname));
            await act('save the uploaded background', () => page.waitForFunction(() =>
              JSON.parse(localStorage.getItem('kanto.chat-background'))?.image.startsWith('data:image/webp;')));
            const preview = role('img', 'Chat background preview').and(page.locator('img[src^="data:image/webp;"]'));
            await ready(preview);
            await click(page.locator('.settings-release-close'));
            await ready(role('textbox', 'Message Kanto Bot'));
            await act('decode the uploaded background on the chat', () => page.waitForFunction(() => {
              const image = document.querySelector('img.kanto-wide-backdrop-art[src^="data:image/webp;"]');
              return image?.complete && image.naturalWidth > 0;
            }));
          }
        }
        if (screen.hover) {
          const options = role('group', 'Helper').locator(':scope > .row-options');
          await act('show the hovered bot options', () => page.waitForFunction(() => {
            const options = document.querySelector('.sidebar-bot-row:hover > .row-options');
            return options && getComputedStyle(options).opacity === '1';
          }));
          assert.equal(await options.count(), 1);
        } else {
          await act('move pointer off controls', () => page.mouse.move(0, 0));
        }
        if (screen.action !== 'agent-save' && screen.view !== 'branch-picker'
          && screen.importPhase !== 'pending'
          && !(screen.view === 'retry-turn' && screen.phase === 'pending')
          && !(screen.view === 'browser-profiles' && screen.phase.endsWith('-pending'))) await screenshot(browserPaint ? 'allow' : 'disabled');
        if (screen.view === 'paste' && screen.phase === 'peek') {
          const editor = role('textbox', 'Message Kanto Bot');
          const pill = button('Pasted · 42 lines');
          const peek = role('dialog', 'Pasted · 42 lines');
          await click(peek.getByRole('button', {name: 'Expand', exact: true}));
          assert((await editor.inputValue()).includes('tests/test_pipeline.py::test_window_41'));
          await editor.press('Control+z');
          await ready(pill);
          await click(pill);
          await click(peek.getByRole('button', {name: 'Remove', exact: true}));
          const draft = await editor.inputValue();
          if (screen.short) assert.match(draft, /to check it\.[ \t]*\nCheck the sample sizes\./);
          else assert(draft.endsWith('to check it. '));
          await act('remove paste chip with Remove', () => pill.waitFor({state: 'detached'}));
        }
        if (screen.view === 'mention' && screen.phase === 'chips') {
          await click(button('Send message'));
          await ready(page.getByText('I got both mentions.', {exact: true}).last());
          await act('the sent agent chip is its name only: no @, letter tile or icon', async () => {
            const chip = page.locator('.sent-mark[title="Reviewer"]').last();
            assert.equal((await chip.textContent()).trim(), 'Reviewer');
            assert.equal(await chip.locator('svg, img').count(), 0);
          });
          await act('finish the mentions reply', () => button('Stop generating').waitFor({state: 'detached'}));
        }
        if (screen.queueMessage) {
          const editor = role('textbox', 'Message Kanto Bot');
          const queue = role('list', 'Queued messages');
          await act('edit, remove, and drain the real queue', async () => {
            await queue.getByRole('button', {name: 'Edit', exact: true}).click();
            const edit = queue.getByRole('textbox', {name: 'Edit queued message'});
            await edit.fill('Confirm queued citations.');
            await edit.press('Enter');
            await ready(queue.getByText('Confirm queued citations.', {exact: true}));
            await editor.fill('Discard this queued draft.');
            await click(button('Queue message'));
            await queue.getByRole('listitem').filter({hasText: 'Discard this queued draft.'})
              .getByRole('button', {name: 'Remove', exact: true}).click();
            await editor.fill('Summarize the queued comparison.');
            await editor.press('Enter');
            await ready(queue.getByText('Summarize the queued comparison.', {exact: true}));
            assert.deepEqual(await queue.locator('.composer-queue-text').allTextContents(),
              ['Confirm queued citations.', 'Summarize the queued comparison.']);
            await editor.fill('Keep this separate draft.');
            assert(releaseBarWorker, 'the active run is waiting for its worker');
            releaseBarWorker();
            const thread = role('region', 'Conversation');
            await ready(thread.getByText('Queued citations checked.', {exact: true}));
            await ready(thread.getByText('Queued comparison summarized.', {exact: true}));
            await queue.waitFor({state: 'detached'});
            assert.equal(await editor.inputValue(), 'Keep this separate draft.');
            assert.deepEqual((await thread.locator('[data-message-role="user"]').allTextContents()).slice(-2),
              ['Confirm queued citations.', 'Summarize the queued comparison.']);
          });
        }
        if (screen.previousAgent) {
          await click(role('group', 'Switch chat').getByRole('button', {name: /^Previous\s*1$/}));
          await ready(role('region', 'Subagent activity').getByText(/summarize the notes/i).first());
        }
        if (screen.tapSwitch) {
          await act('replace the spinner with new output after the worker finishes', async () => {
            assert(releaseBarWorker, 'the worker still has a live model stream');
            releaseBarWorker();
            await ready(page.locator('.agent-switch-toggle .agent-lead-dot'));
            await page.locator('.agent-switch-list .agent-choice button.agent-switch-row').first().tap();
            await ready(role('region', 'Conversation').getByText('The comparison is ready.', {exact: true}));
          });
        }
        if (screen.view === 'question' && !['answered', 'dismissed', 'stopped'].includes(screen.question)) {
          await dismissQuestion();
        }
        if (screen.activity === 'live' || screen.notice === 'retry') {
          await click(button('Stop generating'));
          await act('finish the live review', () => button('Stop generating').waitFor({state: 'detached'}));
        }
        await checkPage();
      } catch (error) {
        session.failedStep = session.step;
        throw error;
      } finally {
        activityReview = false;
        holdReview = false;
        try {
          try {
            if (resetBrowserProfiles) await resetBrowserProfiles();
            if (barChat) await cancelBarWorkers();
            if (cancelSidebarRun) await cancelSidebarRun();
          } finally {
            if (!signal.aborted) session.step = 'close browser context';
            await closeContext(session);
          }
        } catch (error) {
          throw new CaptureGroupError('Could not clean up the screen.', {cause: error});
        }
      }
      signal.throwIfAborted();
      if (stopRequested) throw new Error('Capture interrupted.');
      // Publish only after all checks and context cleanup succeed. Don't yield
      // between checking cancellation and publishing the finished image.
      renameSync(`${png}.tmp`, png);
      console.log(`STEP ${screen.name} EXIT=0 (${Math.round(performance.now() - start)}ms)`);
      sessions.delete(screen);
    }, async (screen, error) => {
      const session = sessions.get(screen);
      sessions.delete(screen);
      if (error instanceof ScreenSkipped) {
        console.log(`STEP ${screen.name} SKIP: ${error.message}`);
        // The runner counts this screen as skipped, not missing, and prints why.
        await writeFile(`${output}/${screen.layout}/${screen.name}.skipped`, error.message + '\n');
        try {
          await deadline(closeContext(session), 5000, () => new Error("Couldn't close the browser context."));
        } catch (error) {
          throw new CaptureGroupError('Could not close the browser context.', {cause: error});
        }
        return;
      }
      const {step, failedStep, pageErrors, consoleErrors} = session;
      const details = pageErrors.length
        ? '\nBrowser exceptions:\n' + pageErrors.join('\n\n')
          + (consoleErrors.length ? '\nBrowser console (errors):\n' + consoleErrors.join('\n') : '')
        : '';
      const cause = error instanceof CaptureGroupError && error.cause
        ? `: ${error.cause.message.split('\n')[0]}` : '';
      const message = `${screen.name}: ${failedStep ?? step}: ${error.message.split('\n')[0]}${cause}`;
      failures.push(message + details);
      failedScreens.add(screen);
      console.error(`STEP ${screen.name} EXIT=${error.name === 'ScreenTimeout' ? 124 : 1}: ${message}`);
      if (error instanceof CaptureGroupError) throw error;
      try {
        await deadline(closeContext(session), 5000, () => new Error("Couldn't close the browser context."));
      } catch (error) {
        throw new CaptureGroupError('Could not close the browser context.', {cause: error});
      }
    });
  } catch (error) {
    discardGroup = error instanceof CaptureGroupError;
    if (discardGroup) console.error(error);
    const step = discardGroup ? 'capture group' : setup.step;
    for (const screen of screens) {
      if (!failedScreens.has(screen)) failures.push(`${screen.name}: ${step}: ${error.message.split('\n')[0]}`);
    }
    console.error(failures.join('\n'));
  } finally {
    try {
      await writeFile(`${state}/failures.tmp`, failures.length ? failures.join('\n') + '\n' : '');
      await rename(`${state}/failures.tmp`, `${state}/failures.txt`);
    } finally {
      try {
        await closeBrowser();
      } catch (error) {
        console.error(`Capture group cleanup: ${error.message}`);
        process.exitCode = 2;
      } finally {
        await new Promise(resolve => {
          model.close(resolve);
          // The daemon's browser can retain an idle connection to the local page.
          // Do not wait for that browser to stop before letting Python stop it.
          model.closeAllConnections();
        });
      }
    }
  }
  if (discardGroup) process.exitCode = DISCARD_GROUP_EXIT;
  process.exitCode ??= failures.length || stopRequested ? 1 : 0;
  console.log(`${process.exitCode === 0 ? 'PASS' : 'FAIL'}: ${screens.length} requested screens; ${failures.length} screenshot failures.`);
}
