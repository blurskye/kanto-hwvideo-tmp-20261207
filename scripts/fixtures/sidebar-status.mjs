// Give real, authorized chats controlled response snapshots for visual coverage.
// No provider throttling, waits for a remote model, or application-side fixtures.
import assert from 'node:assert/strict';

const STATES = [
  ['Limited', 'limited'], ['Working', 'working'], ['Failed', 'failed'],
  ['New', 'done'], ['Idle', null], ['Question', 'question'], ['Bot ask', 'ask'],
];
// Rows mark exceptions only: needs you, usage limit, working and failed. A
// finished unseen chat ("done") and an idle one show just their time.
const MARK = {
  ask: ['.row-mark[data-mark="needs"]', 'Needs you'],
  question: ['.row-mark[data-mark="needs"]', 'Needs you'],
  limited: ['.row-mark[data-mark="limit"]', 'Usage limit'],
  working: ['.k-spinner', 'Working'],
  failed: ['.row-failed', /^Failed\b/],
};
const ANY_MARK = '.row-mark, .k-spinner, .row-failed';

export async function seedSidebarMatrix(page, ok, main, withBots) {
  const rows = [];
  const now = Math.floor(Date.now() / 1000);
  for (const [title, glyph] of STATES) {
    const id = await ok('/api/app/chat/create', {title});
    let bot;
    if (withBots || glyph === 'ask') {
      bot = await ok('/api/bots/create', {draft: {
        name: `${title} bot`, avatar_seed: `capture-status-${glyph ?? 'idle'}`,
        agent_id: main.id, provider: 'custom', model: 'capture-model',
      }});
      await ok('/api/chats/bots/add', {chat_id: id, bot_id: bot.id});
    }
    rows.push({id, title, glyph, bot});
  }
  const byId = new Map(rows.map(row => [row.id, row]));
  const byBot = new Map(rows.filter(row => row.bot).map(row => [row.bot.id, row]));
  function decorate(chat) {
    const row = byId.get(chat.id);
    if (!row) return chat;
    if (row.glyph === 'limited') return {...chat, limited: true};
    if (row.glyph === 'done') return {...chat, seen_through: 0, last_message_id: 1};
    return chat;
  }
  await page.route('**/api/conversations/page', async route => {
    const request = route.request().postDataJSON().request;
    if (!['All', 'Unassigned'].includes(request.group) || request.query) return route.continue();
    const response = await route.fetch();
    assert.equal(response.status(), 200);
    const result = await response.json();
    const chats = result.chats.filter(chat => byId.has(chat.id)).map(decorate);
    await route.fulfill({response, json: {...result, chats}});
  });
  if (withBots) {
    await page.route('**/api/bots/list', async route => {
      const response = await route.fetch();
      assert.equal(response.status(), 200);
      const result = await response.json();
      // Input order intentionally puts both waiting bots last. The fixture
      // creates its entire roster above; it fits on this one server page.
      assert.equal(result.next, null);
      const bots = result.bots.filter(bot => byBot.has(bot.id));
      bots.sort((a, b) => rows.indexOf(byBot.get(a.id)) - rows.indexOf(byBot.get(b.id)));
      await route.fulfill({response, json: {bots, next: null}});
    });
  }
  const feed = rows.flatMap(({id, title, glyph, bot}) => {
    let kind;
    if (glyph === 'ask') kind = {kind: 'bot_ask', ask_id: 'capture-bot-ask', run_id: 'capture-ask',
      bot_name: bot.name, action: 'Review the notes', command: null, scope: 'commands'};
    if (glyph === 'question') kind = {kind: 'question', question: {
      id: 'capture-question', chat_id: id, run_id: 'capture-question-run', tool_call_id: 'capture-choice',
      questions: [{question: 'Which notes should we use?', options: [{label: 'This week'}, {label: 'Last week'}]}],
      created_at: now, answers: null, answered_at: null, status: 'pending',
    }};
    if (glyph === 'failed') kind = {kind: 'failed_run', run_id: 'capture-failed', title,
      message: 'The review did not finish.', settled_at: now};
    const eventId = kind?.kind === 'failed_run' ? `run-failed:${kind.run_id}`
      : kind?.kind === 'bot_ask' ? `bot-ask:${kind.ask_id}`
      : kind?.kind === 'question' ? `question:${kind.question.id}` : null;
    return kind ? [{event_id: eventId, kind, bot_id: bot?.id ?? null,
      project_id: null, chat_id: id, since: now, seen: false}] : [];
  });
  await page.route('**/api/attention/list', route => route.fulfill({json: {count: feed.length, copy_count: 0, rows: feed}}));
  return rows;
}

export async function verifyStatus(row, glyph, idleLabel = 'Idle') {
  await row.waitFor({state: 'visible'});
  const marks = row.locator(ANY_MARK);
  const mark = MARK[glyph];
  if (mark) {
    const [selector, name] = mark;
    await row.locator(selector).and(row.getByRole('img', {name, exact: typeof name === 'string'})).waitFor({state: 'visible'});
    assert.equal(await marks.count(), 1, `${glyph} shows one mark`);
  } else {
    assert.equal(await marks.count(), 0, `${idleLabel} has no mark`);
  }
}

// A Bots row says only two things, as the mock's sidebar does: the glowing dot
// after the name while it needs you, and "Running · <chat>" in place of its last
// words while it works. Rows draw no typing badge (the face has badge off).
export async function verifyBotStatus(row, glyph) {
  await row.waitFor({state: 'visible'});
  const needs = glyph === 'ask' || glyph === 'question';
  await row.locator(':is(.sidebar-bot-needs, .phone-bot-needs)').first().waitFor({state: needs ? 'visible' : 'detached'});
  const running = row.locator(':is(.sidebar-bot-detail, .phone-bot-detail)').filter({hasText: /^Running · /});
  await running.first().waitFor({state: glyph === 'working' ? 'visible' : 'detached'});
  assert.equal(await row.locator('.bot-avatar-working').count(), 0, 'a Bots row has no typing badge');
  assert.equal(await row.locator(ANY_MARK).count(), 0, 'a Bots row has no chat-row marks');
}

// What a row showed, without the face art, for the failure log.
export async function describeRow(row) {
  return await row.evaluate(el => {
    const copy = el.cloneNode(true);
    for (const art of copy.querySelectorAll('svg')) art.replaceWith('[svg]');
    return copy.outerHTML.replace(/\s+/g, ' ').replace(/ data-dioxus-id="\d+"/g, '').slice(0, 1600);
  }).catch(() => 'row not found');
}
