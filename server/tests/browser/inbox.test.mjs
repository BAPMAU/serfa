// The dashboard closes and reopens questions with its key (contract v5). POST /closures: picked by
// checkbox or by a row's « Archiver », all cancelled at once with one optional comment. POST /reopenings:
// a row's « Rouvrir », then the message for the agent, which does not come back by itself.
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';

let browser;
before(async () => { browser = await chromium.launch({ channel: 'chrome' }); });
after(async () => { await browser?.close(); });

const origin = 'http://localhost';
const key = 'k'.repeat(64);
const path = fileURLToPath(new URL('../../src/dashboard.html', import.meta.url));
const ask = (id, title) => ({ id, schema: { title }, created_at: new Date().toISOString(), answers: [],
  page_url: `${origin}/questions/${id}/page?key=x` });

// The dashboard with a fake serfa: GET /questions lists `questions`, POST /closures answers `reply`.
async function inbox(t, reply, first = {}) {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  let questions = [{ ...ask('a', 'Question A'), ...first }, ask('b', 'Question B'), ask('c', 'Question C')];
  const posts = [];
  await page.route('**/*', route => route.abort());
  await page.route(origin + '/', route => route.fulfill({ path, contentType: 'text/html' }));
  await page.route(origin + '/questions', route => route.fulfill({ json: questions }));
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
  await page.getByRole('checkbox', { name: 'Sélectionner Question A' }).check();
  await page.getByRole('checkbox', { name: 'Sélectionner Question C' }).check();
  await page.getByText('2 sélectionnées').waitFor();
  await page.getByText('Un agent qui attend la réponse s’arrête.').waitFor();
  await page.getByPlaceholder('Commentaire (facultatif)').fill('  plus utile  ');
  await page.locator('#close').click();
  await page.getByRole('button', { name: /^Archivées\s*2$/ }).waitFor();
  assert.deepEqual(posts, [{ body: { ids: ['a', 'c'], reason: 'cancelled', comment: 'plus utile' }, auth: `Bearer ${key}` }]);
  assert.equal(await page.locator('#act').isHidden(), true);
  assert.deepEqual(await page.locator('li.q .title').allTextContents(), ['Question B']);
  await page.getByRole('button', { name: /^Archivées/ }).click();
  assert.equal(await page.locator('li.q', { hasText: 'Question A' }).getByText('archivée', { exact: true }).count(), 1);
  assert.equal(await page.locator('li.q', { hasText: '« plus utile »' }).count(), 2);
  assert.equal(await page.locator('li.q input[type=checkbox]').count(), 0, 'a closed question cannot be picked');
});

test('a row’s « Archiver » picks that question alone, and the comment stays optional', async t => {
  const { page, posts } = await inbox(t, [200, []]);
  await page.getByRole('checkbox', { name: 'Sélectionner Question A' }).check();
  await page.locator('li.q', { hasText: 'Question B' }).getByRole('button', { name: 'Archiver' }).click();
  await page.getByText('1 sélectionnée').waitFor();
  await page.getByPlaceholder('Commentaire (facultatif)').press('Enter');
  await page.getByRole('button', { name: /^Archivées\s*1$/ }).waitFor();
  assert.deepEqual(posts.map(p => p.body), [{ ids: ['b'], reason: 'cancelled' }]);
});

test('a refused closure closes nothing, says why and keeps the selection', async t => {
  const refusal = { error: { code: 'question_closed', message: 'question "a" is closed already' } };
  const { page, posts } = await inbox(t, [409, refusal]);
  await page.getByRole('checkbox', { name: 'Sélectionner Question A' }).check();
  await page.locator('#close').click();
  await page.getByText(/Rien n’a été archivé : question "a" is closed already/).waitFor();
  assert.equal(posts.length, 1);
  assert.equal(await page.getByText('1 sélectionnée').isVisible(), true);
  assert.equal(await page.locator('li.q').count(), 3);
});

// Two answers before the closure, one since. The agent may have handled none, even of the first two:
// the message gives no count, it has the agent read the question again.
const at = s => new Date(Date.parse('2026-12-01T10:00:00Z') + s * 1000).toISOString();
const archived = {
  answers: [0, 1, 5].map(s => ({ comment: 'x', valid: false, created_at: at(s), provenance: 'question_key' })),
  closure: { reason: 'cancelled', closed_at: at(3), provenance: 'dashboard_key' },
};

test('« Rouvrir » reopens the question and gives the message for its agent', async t => {
  const { page, posts } = await inbox(t, [200, []], archived);
  await page.evaluate(() => { navigator.clipboard.writeText = async text => { window.copied = text; }; });
  await page.getByRole('button', { name: /^Archivées/ }).click();
  await page.locator('li.q', { hasText: 'Question A' }).getByRole('button', { name: 'Rouvrir' }).click();
  await page.getByText(/« Question A » est rouverte/).waitFor();
  assert.deepEqual(posts, [{ body: { ids: ['a'] }, auth: `Bearer ${key}` }]);
  await page.getByRole('button', { name: /^Archivées\s*0$/ }).waitFor();
  const message = 'La question Serfa a est rouverte. Relis-la avec serfa show a --json et traite les réponses que tu n’as pas encore traitées. '
    + 'S’il te faut encore une réponse, reprends l’attente avec serfa watch a --after N --json, où N est le nombre de réponses relues.';
  assert.equal(await page.locator('#message').textContent(), message);
  await page.getByRole('button', { name: 'Copier' }).click();
  await page.getByRole('button', { name: 'Copié' }).waitFor();
  assert.equal(await page.evaluate(() => window.copied), message);
  await page.getByRole('button', { name: 'Fermer' }).click();
  assert.equal(await page.locator('#reopened').isHidden(), true);
});

test('a refused reopening says why and leaves the question archived', async t => {
  const refusal = { error: { code: 'question_open', message: 'question "a" is open already' } };
  const { page } = await inbox(t, [409, refusal], archived);
  await page.getByRole('button', { name: /^Archivées/ }).click();
  await page.getByRole('button', { name: 'Rouvrir' }).click();
  await page.getByText(/Rien n’a été rouvert : question "a" is open already/).waitFor();
  assert.equal(await page.locator('#message').isHidden(), true);
  await page.getByRole('button', { name: /^Archivées\s*1$/ }).waitFor();
});
