// The dashboard closes and reopens questions with its key (contract v5). POST /closures: picked by
// checkbox or by "Archive" in a row's menu, all cancelled at once with one optional comment. POST /reopenings:
// "Reopen" in a row's menu, then the message for the agent, which does not come back by itself.
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';
import { pale } from './contrast.mjs';

let browser;
before(async () => { browser = await chromium.launch({ channel: 'chrome' }); });
after(async () => { await browser?.close(); });

const origin = 'http://localhost';
const key = 'k'.repeat(64);
const path = fileURLToPath(new URL('../../src/dashboard.html', import.meta.url));
const ask = (id, title) => ({ id, schema: { title }, created_at: new Date().toISOString(), answers: [],
  page_url: `${origin}/forms/${id}/page?key=x` });

// The dashboard with a fake serfa: GET /forms lists `questions`, POST /closures answers `reply`.
async function inbox(t, reply, first = {}) {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  let questions = [{ ...ask('a', 'Question A'), ...first }, ask('b', 'Question B'), ask('c', 'Question C')];
  const posts = [];
  await page.route('**/*', route => route.abort());
  await page.route(origin + '/', route => route.fulfill({ path, contentType: 'text/html' }));
  await page.route(origin + '/forms', route => route.fulfill({ json: questions }));
  await page.route(origin + '/closures', async route => {
    const request = route.request();
    posts.push({ body: request.postDataJSON(), auth: await request.headerValue('authorization') });
    const [status, json] = reply;
    if (status === 200) {
      const closure = { reason: 'cancelled', closed_at: new Date().toISOString(), provenance: 'dashboard_key',
        ...(request.postDataJSON().comment && { comment: request.postDataJSON().comment }) };
      questions = questions.map(q => request.postDataJSON().ids.includes(q.id) ? { ...q, closure } : q);
    }
    return route.fulfill({ status, json });
  });
  await page.route(origin + '/reopenings', async route => {
    const request = route.request();
    posts.push({ body: request.postDataJSON(), auth: await request.headerValue('authorization') });
    const [status, json] = reply;
    if (status === 200) questions = questions.map(({ closure, ...q }) => ({ ...q, reopened_at: new Date().toISOString() }));
    return route.fulfill({ status, json });
  });
  await page.goto(`${origin}/#key=${key}`);
  await page.getByText('Question B').waitFor();
  return { page, posts };
}

test('the dashboard cancels the picked questions at once, with one comment', async t => {
  const { page, posts } = await inbox(t, [200, []]);
  await page.getByRole('checkbox', { name: 'Select Question A' }).check();
  await page.getByRole('checkbox', { name: 'Select Question C' }).check();
  await page.getByText('2 selected').waitFor();
  await page.getByText('An agent waiting for the answer stops.').waitFor();
  await page.getByPlaceholder('Comment (optional)').fill('  plus utile  ');
  await page.locator('#close').click();
  await page.getByRole('button', { name: /^Archived\s*2$/ }).waitFor();
  assert.deepEqual(posts, [{ body: { ids: ['a', 'c'], reason: 'cancelled', comment: 'plus utile' }, auth: `Bearer ${key}` }]);
  assert.equal(await page.locator('#act').isHidden(), true);
  assert.deepEqual(await page.locator('li.q .title').allTextContents(), ['Question B']);
  await page.getByRole('button', { name: /^Archived/ }).click();
  assert.equal(await page.locator('li.q', { hasText: 'Question A' }).getByText('archived', { exact: true }).count(), 1);
  assert.equal(await page.locator('li.q', { hasText: '“plus utile”' }).count(), 2);
  assert.equal(await page.locator('li.q input[type=checkbox]').count(), 0, 'a closed question cannot be picked');
});

test('a row’s "Archive" picks that question alone, and the comment stays optional', async t => {
  const { page, posts } = await inbox(t, [200, []]);
  await page.getByRole('checkbox', { name: 'Select Question A' }).check();
  await page.locator('li.q', { hasText: 'Question B' }).locator('summary').click();
  await page.locator('li.q', { hasText: 'Question B' }).getByRole('button', { name: 'Archive' }).click();
  await page.getByText('1 selected').waitFor();
  await page.getByPlaceholder('Comment (optional)').press('Enter');
  await page.getByRole('button', { name: /^Archived\s*1$/ }).waitFor();
  assert.deepEqual(posts.map(p => p.body), [{ ids: ['b'], reason: 'cancelled' }]);
});

test('a row’s menu closes on Escape, on a click elsewhere and when another opens', async t => {
  const { page } = await inbox(t, [200, []]);
  const menu = n => page.locator('li.q', { hasText: `Question ${n}` }).locator('summary');
  const archive = page.locator('.menu').getByRole('button', { name: 'Archive' });
  assert.equal(await archive.count(), 0, 'closed at first');
  await menu('A').click();
  assert.equal(await archive.count(), 1);
  await page.keyboard.press('Escape');
  assert.equal(await archive.count(), 0);
  assert.equal(await menu('A').evaluate(n => n === document.activeElement), true, 'the focus stays on the row');
  await page.keyboard.press('Enter');
  assert.equal(await archive.count(), 1, 'the keyboard opens it');
  await menu('B').click();
  assert.equal(await archive.count(), 1, 'one menu at a time');
  // Down to its lower edge, the menu is over the next row's button.
  await archive.hover({ position: { x: 10, y: (await archive.boundingBox()).height - 2 } });
  await page.locator('#summary').click();
  assert.equal(await archive.count(), 0);
});

test('on a phone, a row keeps its width for its text and nothing overflows', async t => {
  const { page } = await inbox(t, [200, []], { id: 'atelier-choix-du-prestataire-20261224' });
  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 700 });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
    const [row, body, split] = await Promise.all(['li.q', 'li.q .body', 'li.q .split'].map(s => page.locator(s).first().boundingBox()));
    assert.ok(body.width > row.width * .75, `${body.width} of ${row.width}`);
    assert.ok(split.y >= body.y + body.height, 'the button is below the text');
  }
});

test('a refused closure closes nothing, says why and keeps the selection', async t => {
  const refusal = { error: { code: 'form_closed', message: 'form "a" is closed already' } };
  const { page, posts } = await inbox(t, [409, refusal]);
  await page.getByRole('checkbox', { name: 'Select Question A' }).check();
  await page.locator('#close').click();
  await page.getByText(/Nothing was archived: form "a" is closed already/).waitFor();
  assert.equal(posts.length, 1);
  assert.equal(await page.getByText('1 selected').isVisible(), true);
  assert.equal(await page.locator('li.q').count(), 3);
});

test('a comment too long for the forms picked says what to do, and stays', async t => {
  const refusal = { error: { code: 'closure_too_large', message: 'this comment is too long' } };
  const { page } = await inbox(t, [413, refusal]);
  await page.getByRole('checkbox', { name: 'Select Question A' }).check();
  await page.getByRole('checkbox', { name: 'Select Question B' }).check();
  await page.getByPlaceholder('Comment (optional)').fill('trop long');
  await page.locator('#close').click();
  await page.getByText('Nothing was archived: this comment is too long for 2 forms at once. '
    + 'Shorten it, or archive fewer forms at once.', { exact: true }).waitFor();
  assert.equal(await page.getByPlaceholder('Comment (optional)').inputValue(), 'trop long');
  assert.equal(await page.getByText('2 selected').isVisible(), true);
});

// Two answers before the closure, one since. The agent may have handled none, even of the first two:
// the message gives no count, it has the agent read the question again.
const at = s => new Date(Date.parse('2026-12-01T10:00:00Z') + s * 1000).toISOString();
const archived = {
  answers: [0, 1, 5].map(s => ({ comment: 'x', valid: false, created_at: at(s), provenance: 'question_key' })),
  closure: { reason: 'cancelled', closed_at: at(3), provenance: 'dashboard_key' },
};

test('"Reopen" reopens the question and gives the message for its agent', async t => {
  const { page, posts } = await inbox(t, [200, []], archived);
  await page.evaluate(() => { navigator.clipboard.writeText = async text => { window.copied = text; }; });
  await page.getByRole('button', { name: /^Archived/ }).click();
  await page.locator('li.q', { hasText: 'Question A' }).locator('summary').click();
  await page.locator('li.q', { hasText: 'Question A' }).getByRole('button', { name: 'Reopen' }).click();
  await page.getByText(/“Question A” is reopened/).waitFor();
  assert.deepEqual(posts, [{ body: { ids: ['a'] }, auth: `Bearer ${key}` }]);
  await page.getByRole('button', { name: /^Archived\s*0$/ }).waitFor();
  const message = 'The Serfa form a is reopened. Read it again with serfa show a --json and handle the answers you have not handled yet. '
    + 'If you still need an answer, resume the wait with serfa watch a --after N --json, where N is the number of answers you just read.';
  assert.equal(await page.locator('#message').textContent(), message);
  await page.getByRole('button', { name: 'Copy' }).click();
  await page.getByRole('button', { name: 'Copied' }).waitFor();
  assert.equal(await page.evaluate(() => window.copied), message);
  await page.getByRole('button', { name: 'Dismiss' }).click();
  assert.equal(await page.locator('#reopened').isHidden(), true);
});

test('a refused reopening says why and leaves the question archived', async t => {
  const refusal = { error: { code: 'form_open', message: 'form "a" is open already' } };
  const { page } = await inbox(t, [409, refusal], archived);
  await page.getByRole('button', { name: /^Archived/ }).click();
  await page.locator('li.q summary').click();
  await page.getByRole('button', { name: 'Reopen' }).click();
  await page.getByText(/Nothing was reopened: form "a" is open already/).waitFor();
  assert.equal(await page.locator('#message').isHidden(), true);
  await page.getByRole('button', { name: /^Archived\s*1$/ }).waitFor();
});

// serfa answers, but cannot serve the list now (docs/errors.md): that is not a stopped serfa.
const busy = route => route.fulfill({ status: 503, json: { error: { code: 'server_busy', message: 'serfa is busy: try again' } } });
const back = page => page.evaluate(() => { document.dispatchEvent(new Event('visibilitychange', { bubbles: true })); });

test('a list that serfa cannot give keeps the one on screen, says why and can be tried again', async t => {
  const { page } = await inbox(t, [200, []]);
  await page.route(origin + '/forms', busy);
  await back(page);
  await page.getByText('Serfa cannot give the list now: 503 · serfa is busy: try again', { exact: true }).waitFor();
  assert.equal(await page.getByText(/Cannot reach/).count(), 0);
  assert.equal(await page.locator('li.q').count(), 3, 'the list stays');
  await page.unroute(origin + '/forms', busy);
  await page.getByRole('button', { name: 'Try again' }).click();
  await page.locator('#trouble').waitFor({ state: 'hidden' });
  assert.equal(await page.locator('li.q').count(), 3);

  // With no list yet, the same: back from a form, the confirmation comes with the list.
  await page.route(origin + '/forms', busy);
  await page.evaluate(() => { location.hash = 'answered=b'; });
  await page.getByText(/^Serfa cannot give the list now: 503/).waitFor();
  assert.equal(await page.getByText('Loading…').count(), 0);
  await page.route(origin + '/forms', route => route.fulfill({ json: [
    { ...ask('b', 'Question B'), answers: [{ comment: 'x', valid: true, created_at: at(0) }] }, ask('c', 'Question C')] }));
  await page.getByRole('button', { name: 'Try again' }).click();
  await page.getByText('Answer to “Question B” saved.').waitFor();
  assert.equal(await page.locator('li.q').count(), 1);

  // A key that no longer opens anything is not a trouble of serfa.
  await page.route(origin + '/forms', busy);
  await back(page);
  await page.locator('#trouble').waitFor();
  await page.route(origin + '/forms', route => route.fulfill({ status: 401, json: {} }));
  await page.getByRole('button', { name: 'Try again' }).click();
  await page.getByText(/^Open the dashboard with the link/).waitFor();
  assert.equal(await page.locator('#trouble').isHidden(), true);
});

test('a serfa that does not answer is said so, and the list stays', async t => {
  const { page } = await inbox(t, [200, []]);
  const stopped = route => route.abort();
  await page.route(origin + '/forms', stopped);
  await back(page);
  await page.getByText(/^Cannot reach Serfa: /).waitFor();
  assert.equal(await page.locator('li.q').count(), 3);
  await page.getByRole('button', { name: 'Try again' }).waitFor();
});

test('an archiving that worked is not reported as a failure when the list cannot follow', async t => {
  const { page, posts } = await inbox(t, [200, []]);
  await page.getByRole('checkbox', { name: 'Select Question A' }).check();
  await page.route(origin + '/forms', busy);
  await page.locator('#close').click();
  await page.getByText(/^Serfa cannot give the list now: 503/).waitFor();
  assert.equal(posts.length, 1);
  assert.equal(await page.locator('#act').isHidden(), true);
  assert.equal(await page.getByText(/Cannot reach|Nothing was archived/).count(), 0);
});

test('a tab keeps the focus once it is opened, and when the list reloads', async t => {
  const { page } = await inbox(t, [200, []]);
  const focused = () => page.evaluate(() => document.activeElement.textContent);
  await page.getByRole('button', { name: /^Answered/ }).focus();
  await page.keyboard.press('Enter');
  await page.getByText('No forms.').waitFor();
  assert.match(await focused(), /^Answered/);
  await page.keyboard.press('Tab');
  assert.match(await focused(), /^Archived/, 'the next tab is one key away');
  const reloaded = page.waitForResponse(origin + '/forms');
  await back(page);
  await reloaded;
  await page.waitForTimeout(100);
  assert.match(await focused(), /^Archived/);
});

test('what a form says is in no declared language, and the interface is in English', async t => {
  const { page } = await inbox(t, [200, []], { ...archived, closure: { ...archived.closure, comment: 'plus utile' } });
  const lang = text => page.getByText(text, { exact: true }).first().evaluate(n => n.closest('[lang]').lang);
  assert.equal(await lang('Question B'), '');
  assert.equal(await lang('pending'), 'en');
  await page.getByRole('button', { name: /^Archived/ }).click();
  assert.equal(await lang('Question A'), '');
  assert.equal(await lang(' · “plus utile”'), '');
  assert.equal(await lang('archived'), 'en');
  await page.locator('li.q summary').click();
  await page.getByRole('button', { name: 'Reopen' }).click();
  await page.getByText(/^“Question A” is reopened/).waitFor();
  const notice = page.locator('#said');
  assert.equal(await notice.evaluate(n => n.closest('[lang]').lang), 'en');
  assert.deepEqual(await notice.locator('[lang=""]').allTextContents(), ['Question A']);
  await page.evaluate(() => { location.hash = 'answered=a'; });
  await page.getByText('Answer to “Question A” saved.').waitFor();
  assert.deepEqual(await notice.locator('[lang=""]').allTextContents(), ['Question A']);
});

for (const scheme of ['light', 'dark']) {
  test(`every text of the dashboard is readable, ${scheme}`, async t => {
    const day = 86400000, ago = n => new Date(Date.now() - n * day).toISOString();
    const { page } = await inbox(t, [409, { error: { code: 'form_closed', message: 'closed already' } }], archived);
    await page.emulateMedia({ colorScheme: scheme });
    const answered = valid => [{ comment: 'x', valid, created_at: ago(1) }];
    await page.route(origin + '/forms', route => route.fulfill({ json: [ask('a', 'Pending'), { ...ask('b', 'No page'), page_url: null },
      { ...ask('c', 'Invalid'), answers: answered(false) }, { ...ask('d', 'Answered'), answers: answered(true) },
      { ...ask('e', 'Archived'), ...archived }] }));
    await page.reload();
    await page.getByRole('button', { name: /^All/ }).click();
    await page.getByRole('checkbox', { name: 'Select Pending' }).check();
    await page.locator('#close').click();
    await page.getByText(/^Nothing was archived/).waitFor();
    await page.locator('li.q', { hasText: 'Archived' }).locator('summary').click();
    await page.getByRole('button', { name: 'Reopen' }).click();
    await page.getByText(/^Nothing was reopened/).waitFor();
    await page.locator('li.q summary').first().click();
    assert.deepEqual(await pale(page), []);
    await page.route(origin + '/forms', busy);
    await back(page);
    await page.getByText(/503/).waitFor();
    assert.deepEqual(await pale(page), []);
    // The confirmation of an answer, and an empty inbox.
    await page.route(origin + '/forms', route => route.fulfill({ json: [{ ...ask('d', 'Answered'), answers: answered(true) }] }));
    await page.evaluate(() => { location.hash = 'answered=d'; });
    await page.getByText('Answer to “Answered” saved.').waitFor();
    await page.getByText('Inbox zero').last().waitFor();
    assert.deepEqual(await pale(page), []);
  });
}
