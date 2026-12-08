import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';

let browser;
before(async () => { browser = await chromium.launch({ channel: 'chrome' }); });
after(async () => { await browser?.close(); });

const endpoint = 'http://localhost/questions/example';
const question = {
  id: 'example', schema: { type: 'object', properties: {} },
  created_at: '2026-01-01T00:00:00Z', answers: [],
};

async function formPage(t, template) {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  const path = fileURLToPath(new URL(`../../../skills/serfa/${template}.html`, import.meta.url));
  // Serve the shipped template and isolate all requests from external services.
  await page.route('**/*', route => route.abort());
  await page.route(endpoint + '/page', route => route.fulfill({ path, contentType: 'text/html' }));
  return page;
}

function stored(valid) {
  return { valid, errors: valid ? [] : [{ path: '', message: 'expected an integer' }] };
}

for (const valid of [true, false]) {
  test(`generic form confirms a ${valid ? 'valid' : 'flagged'} answer and retries history without reposting`, async t => {
    const page = await formPage(t, 'page');
    let reads = 0;
    let writes = 0;
    let failHistory;
    const pendingHistory = new Promise(resolve => { failHistory = resolve; });
    await page.route(endpoint, async route => {
      reads++;
      if (reads === 2) {
        await pendingHistory;
        return route.abort();
      }
      return route.fulfill({ json: question });
    });
    await page.route(endpoint + '/answers', route => {
      writes++;
      return route.fulfill({ status: 201, json: stored(valid) });
    });
    await page.goto(endpoint + '/page');
    await page.locator('textarea.comment').fill('answer');
    // Two submit events in the same turn, before the first POST can resolve.
    await page.locator('form').evaluate(form => { form.requestSubmit(); form.requestSubmit(); });
    try {
      await page.getByText(valid ? 'Réponse enregistrée.' : /non conforme au schéma/).waitFor();
      assert.equal(writes, 1);
    } finally {
      failHistory();
    }
    await page.getByRole('button', { name: 'Actualiser l’historique' }).click();
    await page.getByRole('button', { name: 'Envoyer' }).waitFor();
    assert.equal(reads, 3);
    assert.equal(writes, 1);
  });
}

test('generic form reports an uncertain outcome after an interrupted POST', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => route.abort());
  await page.goto(endpoint + '/page');
  await page.locator('textarea.comment').fill('answer');
  await page.getByRole('button', { name: 'Envoyer' }).click();
  await page.getByText(/Enregistrement incertain/).waitFor();
  assert.equal(await page.getByRole('button', { name: 'Envoyer' }).isEnabled(), true);
});

test('generic form shows a refused POST with its details and lets the person resend', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => route.fulfill({ status: 400, json: { error: {
    code: 'request_invalid', message: 'comment refused', details: [{ path: '/comment', message: 'too long' }] } } }));
  await page.goto(endpoint + '/page');
  await page.locator('textarea.comment').fill('answer');
  await page.getByRole('button', { name: 'Envoyer' }).click();
  await page.getByText('400 · comment refused\n/comment : too long').waitFor();
  assert.equal(await page.getByRole('button', { name: 'Envoyer' }).isEnabled(), true);
});

test('generic form shows why serfa refuses the question, not an unreachable server', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ status: 404, json: { error: {
    code: 'question_not_found', message: 'no question example' } } }));
  await page.goto(endpoint + '/page');
  const msg = page.locator('#app .msg');
  await msg.waitFor();
  assert.equal(await msg.innerText(), 'no question example');
});

for (const outcome of ['valid', 'flagged', 'offline']) {
  test(`briefing retry after a failed POST: ${outcome}`, async t => {
    const page = await formPage(t, 'briefing');
    const comments = [];
    await page.route(endpoint + '/answers', route => {
      comments.push(route.request().postDataJSON().comment);
      if (comments.length === 1 || outcome === 'offline') return route.abort();
      return route.fulfill({ status: 201, json: stored(outcome === 'valid') });
    });
    await page.goto(endpoint + '/page');
    const note = page.locator('[name=note]');
    const send = page.locator('#submit');
    const copy = page.locator('#fallback-text');
    await note.fill('first version');
    await send.click();
    await copy.waitFor();
    assert.match(await copy.inputValue(), /first version/);

    await note.fill('second version');
    await send.click();
    await page.waitForFunction(() => !document.querySelector('#submit').disabled);
    assert.deepEqual(comments, ['first version', 'second version']);
    if (outcome === 'offline') {
      assert.equal(await copy.isVisible(), true);
      const value = await copy.inputValue();
      assert.match(value, /second version/);
      assert.doesNotMatch(value, /first version/);
    } else {
      const status = await page.locator('#status').innerText();
      assert.match(status, outcome === 'valid' ? /✓ Réponse enregistrée/ : /non conforme au schéma/);
      assert.equal(await copy.isVisible(), false);
    }
  });
}
