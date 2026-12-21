// The dashboard closes questions with its key (contract v5, POST /closures): picked by checkbox
// or by a row's « Plus d’actualité », all cancelled at once with one optional comment.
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
async function inbox(t, reply) {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  let questions = [ask('a', 'Question A'), ask('b', 'Question B'), ask('c', 'Question C')];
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
  await page.goto(`${origin}/#key=${key}`);
  await page.getByText('Question A').waitFor();
  return { page, posts };
}

test('the dashboard cancels the picked questions at once, with one comment', async t => {
  const { page, posts } = await inbox(t, [200, []]);
  await page.getByRole('checkbox', { name: 'Sélectionner Question A' }).check();
  await page.getByRole('checkbox', { name: 'Sélectionner Question C' }).check();
  await page.getByText('2 sélectionnées').waitFor();
  await page.getByPlaceholder('Commentaire (facultatif)').fill('  plus utile  ');
  await page.locator('#close').click();
  await page.getByRole('button', { name: /^Fermées\s*2$/ }).waitFor();
  assert.deepEqual(posts, [{ body: { ids: ['a', 'c'], reason: 'cancelled', comment: 'plus utile' }, auth: `Bearer ${key}` }]);
  assert.equal(await page.locator('#act').isHidden(), true);
  assert.deepEqual(await page.locator('li.q .title').allTextContents(), ['Question B']);
  await page.getByRole('button', { name: /^Fermées/ }).click();
  assert.equal(await page.locator('li.q', { hasText: 'Question A' }).getByText('annulée').count(), 1);
  assert.equal(await page.locator('li.q', { hasText: '« plus utile »' }).count(), 2);
  assert.equal(await page.locator('li.q input[type=checkbox]').count(), 0, 'a closed question cannot be picked');
});

test('a row’s « Plus d’actualité » picks that question alone, and the comment stays optional', async t => {
  const { page, posts } = await inbox(t, [200, []]);
  await page.getByRole('checkbox', { name: 'Sélectionner Question A' }).check();
  await page.locator('li.q', { hasText: 'Question B' }).getByRole('button', { name: 'Plus d’actualité' }).click();
  await page.getByText('1 sélectionnée').waitFor();
  await page.getByPlaceholder('Commentaire (facultatif)').press('Enter');
  await page.getByRole('button', { name: /^Fermées\s*1$/ }).waitFor();
  assert.deepEqual(posts.map(p => p.body), [{ ids: ['b'], reason: 'cancelled' }]);
});

test('a refused closure closes nothing, says why and keeps the selection', async t => {
  const refusal = { error: { code: 'question_closed', message: 'question "a" is closed already: a closure is final' } };
  const { page, posts } = await inbox(t, [409, refusal]);
  await page.getByRole('checkbox', { name: 'Sélectionner Question A' }).check();
  await page.locator('#close').click();
  await page.getByText(/Rien n’a été fermé : question "a" is closed already/).waitFor();
  assert.equal(posts.length, 1);
  assert.equal(await page.getByText('1 sélectionnée').isVisible(), true);
  assert.equal(await page.locator('li.q').count(), 3);
});
