import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';

let browser;
before(async () => { browser = await chromium.launch({ channel: 'chrome' }); });
after(async () => { await browser?.close(); });

const endpoint = 'http://localhost/forms/example';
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
    code: 'form_not_found', message: 'no question example' } } }));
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

test('briefing: « Autre » answers {other}, and is asked for its text first', async t => {
  const page = await formPage(t, 'briefing');
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => {
    posts.push(route.request().postDataJSON());
    return route.fulfill({ status: 201, json: stored(true) });
  });
  await page.goto(endpoint + '/page');
  assert.equal(await page.title(), 'Envoi des emails : sortir du chemin de la requête · serfa');
  const other = page.locator('[name="archi:other"]');
  assert.equal(await other.isVisible(), false);
  await page.locator('[name=archi][value=__other]').check();
  assert.match(await page.locator('#progress').innerText(), /^0 \//, 'not answered without its text');
  await page.locator('#submit').click();
  await page.getByText('Précise « Autre » : Quelle architecture d’envoi ?').waitFor();
  assert.equal(await other.evaluate(n => n === document.activeElement), true);
  assert.deepEqual(posts, []);

  await other.fill('  deux files  ');
  await page.locator('[name=v1][value=dlq]').check();
  await page.locator('[name=v1][value=__other]').check();
  await page.locator('[name="v1:other"]').fill('un journal');
  assert.match(await page.locator('#progress').innerText(), /^2 \//);
  await page.locator('#submit').click();
  await page.getByText(/✓ Réponse enregistrée/).waitFor();
  assert.deepEqual(posts, [{ answer: { archi: { other: 'deux files' }, v1: ['dlq', { other: 'un journal' }] }, comment: '' }]);
});

// A required question left empty: nothing leaves, and the page designates it.
// serfa flags such an answer (valid: false) but keeps it, so the page asks before sending.
const other = { type: 'object', properties: { other: { type: 'string', minLength: 1 } }, required: ['other'], additionalProperties: false };
const requiring = (properties, required) => ({ ...question, schema: { type: 'object', properties, required, additionalProperties: false } });

async function posting(t, template, form) {
  const page = await formPage(t, template);
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: form }));
  await page.route(endpoint + '/answers', route => {
    posts.push(route.request().postDataJSON());
    return route.fulfill({ status: 201, json: stored(true) });
  });
  await page.goto(endpoint + '/page');
  // Both pages mark the required questions once they have read the form.
  await page.locator(template === 'page' ? '.req' : '.tag.required').first().waitFor();
  return { page, posts };
}
const missing = page => page.locator('.missing').evaluateAll(all => all.map(n => n.dataset.key));
const focused = page => page.evaluate(() => document.activeElement.name);

test('page: a required question left empty is designated and nothing is sent', async t => {
  const { page, posts } = await posting(t, 'page', requiring({
    color: { title: 'Couleur', enum: ['bleu', 'rouge'] },
    size: { title: 'Taille', type: 'integer' },
    why: { title: 'Raison', type: 'string' },
    print: { title: 'Imprimer', type: 'boolean' },
    tags: { title: 'Étiquettes', type: 'array' },
    note: { type: 'string' },
  }, ['color', 'size', 'why', 'print', 'tags']));
  const send = page.getByRole('button', { name: 'Envoyer' });
  await send.click();
  await page.getByText('Rien n’est parti. Réponse obligatoire : Couleur (et 4 autres)').waitFor();
  assert.deepEqual(await missing(page), ['color', 'size', 'why', 'print', 'tags']);
  assert.equal(await focused(page), 'f_color');
  assert.equal(await page.getByText('Réponds à cette question avant d’envoyer.').count(), 5);

  await page.getByLabel('rouge').check();
  assert.deepEqual(await missing(page), ['size', 'why', 'print', 'tags'], 'an answer clears its mark');
  await page.locator('[data-key=size] input').fill('0');
  await page.locator('[data-key=why] textarea').fill('   ');
  await page.locator('[data-key=print] select').selectOption('false');
  await page.locator('[data-key=tags] textarea').fill('[]');
  await send.click();
  await page.getByText('Réponse obligatoire : Raison', { exact: false }).waitFor();
  assert.deepEqual(await missing(page), ['why'], '0, false and [] are answers, blanks are not');
  assert.equal(await page.locator('[data-key=why] textarea').evaluate(n => n === document.activeElement), true);
  assert.deepEqual(posts, []);

  await page.locator('[data-key=why] textarea').fill('lisible');
  await send.click();
  await page.getByText('Réponse enregistrée.').waitFor();
  assert.deepEqual(posts, [{ answer: { color: 'rouge', size: 0, why: 'lisible', print: false, tags: [] }, comment: '' }]);
});

test('briefing: a required question left empty is designated and nothing is sent', async t => {
  const { page, posts } = await posting(t, 'briefing', requiring({
    archi: { anyOf: [{ enum: ['retry', 'queue', 'saas'] }, other] }, store: { enum: ['pg', 'redis', 'sqs'] },
    delay: { type: 'integer' }, prio: { type: 'array' }, v1: { type: 'array' }, constraints: { type: 'string' },
  }, ['archi', 'store', 'prio', 'v1', 'constraints']));
  const send = page.locator('#submit');
  const status = page.locator('#status');
  await send.click();
  await page.getByText('Rien n’est parti. Réponse obligatoire : Quelle architecture d’envoi ? (et 3 autres)').waitFor();
  // `store` shows only for the queue: the person cannot answer it here.
  assert.deepEqual(await missing(page), ['archi', 'prio', 'v1', 'constraints']);
  assert.equal(await focused(page), 'archi');

  await page.locator('[name=archi][value=queue]').check();
  assert.deepEqual(await missing(page), ['prio', 'v1', 'constraints'], 'an answer clears its mark');
  await page.locator('[name=v1][value=dlq]').check();
  await page.locator('[name=constraints]').fill('aucune');
  await send.click();
  assert.match(await status.innerText(), /Réponse obligatoire : Sur quoi poser la file \? \(et 1 autre\)/);
  assert.deepEqual(await missing(page), ['store', 'prio']);
  await page.locator('[name=store][value=pg]').check();
  await send.click();
  // The order shown may be the right one: keeping it is an answer, without moving anything.
  const keep = page.getByRole('button', { name: 'Garder cet ordre' });
  assert.equal(await keep.evaluate(n => n === document.activeElement), true);
  await keep.click();
  assert.deepEqual(await missing(page), []);
  assert.deepEqual(posts, []);

  await send.click();
  await page.getByText(/✓ Réponse enregistrée/).waitFor();
  assert.deepEqual(posts, [{ answer: { archi: 'queue', store: 'pg', prio: ['rel', 'lat', 'ops', 'cost'], v1: ['dlq'], constraints: 'aucune' }, comment: '' }]);
});

test('briefing: « Autre » answers a required question with its text only', async t => {
  const { page, posts } = await posting(t, 'briefing', requiring({
    archi: { anyOf: [{ enum: ['retry', 'queue', 'saas'] }, other] },
  }, ['archi']));
  await page.locator('[name=archi][value=__other]').check();
  await page.locator('#submit').click();
  await page.getByText('Précise « Autre » : Quelle architecture d’envoi ?').waitFor();
  assert.deepEqual(await missing(page), ['archi']);
  assert.equal(await focused(page), 'archi:other');
  assert.deepEqual(posts, []);
  await page.locator('[name="archi:other"]').fill('deux files');
  assert.deepEqual(await missing(page), []);
  await page.locator('#submit').click();
  await page.getByText(/✓ Réponse enregistrée/).waitFor();
  assert.deepEqual(posts, [{ answer: { archi: { other: 'deux files' } }, comment: '' }]);
});

for (const template of ['page', 'briefing']) {
  test(`${template}: a comment alone answers a form with required questions`, async t => {
    const { page, posts } = await posting(t, template, requiring({ archi: { enum: ['retry', 'queue'] } }, ['archi']));
    await page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').fill('je ne peux pas trancher');
    await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
    await page.getByText(/Réponse enregistrée/).first().waitFor();
    assert.deepEqual(posts, [{ comment: 'je ne peux pas trancher' }]);
  });
}

test('briefing: a question answered by one line of text or a number is sent', async t => {
  const page = await formPage(t, 'briefing');
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => {
    posts.push(route.request().postDataJSON());
    return route.fulfill({ status: 201, json: stored(true) });
  });
  // An agent may write a question as an input instead of a textarea or a scale.
  await page.route(endpoint + '/page', async route => {
    const html = (await readFile(new URL('../../../skills/serfa/briefing.html', import.meta.url), 'utf8'))
      .replace(/<textarea name="constraints"[^]*?<\/textarea>/, '<input type="text" name="constraints">')
      .replace(/<div class="scale">[^]*?<\/div>/, '<input type="number" name="delay">');
    return route.fulfill({ body: html, contentType: 'text/html' });
  });
  await page.goto(endpoint + '/page');
  await page.locator('input[name=constraints]').fill('avant la réponse HTTP');
  await page.locator('input[name=delay]').fill('4');
  await page.locator('#submit').click();
  await page.getByText(/✓ Réponse enregistrée/).waitFor();
  assert.deepEqual(posts, [{ answer: { delay: 4, constraints: 'avant la réponse HTTP' }, comment: '' }]);
});

for (const template of ['page', 'briefing']) {
  for (const valid of [true, false]) {
    test(`${template}: authorization text only follows a valid saved decision`, async t => {
      const page = await formPage(t, template);
      await page.route(endpoint, route => route.fulfill({ json: {
        ...question, schema: { ...question.schema, 'x-serfa-action': 'Publier les commentaires choisis sur la PR 42 de example/project' },
      } }));
      await page.route(endpoint + '/answers', route => route.fulfill({ status: 201, json: stored(valid) }));
      await page.goto(endpoint + '/page');
      await page.getByText(/Action à autoriser/).waitFor();
      await page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').fill('Uniquement la sélection validée');
      await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
      await page.getByText(valid ? /Réponse enregistrée/ : /non conforme au schéma/).first().waitFor();
      const authorization = page.locator('textarea.authorization-text');
      if (valid) {
        await authorization.waitFor();
        const value = await authorization.inputValue();
        assert.match(value, /J’autorise/);
        assert.match(value, /PR 42 de example\/project/);
        assert.match(value, /example/);
        assert.match(value, /Uniquement la sélection validée/);
      } else assert.equal(await authorization.count(), 0);
    });
  }
}

for (const template of ['page', 'briefing']) {
  test(`${template}: copying uses the saved selection and edits dismiss it`, async t => {
    const page = await formPage(t, template);
    await page.addInitScript(() => {
      window.copied = [];
      Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => window.copied.push(text) } });
    });
    const action = 'Publier <img src=x onerror=alert(1)> sur example/project PR 42';
    await page.route(endpoint, route => route.fulfill({ json: {
      ...question, schema: { ...question.schema, 'x-serfa-action': action },
    } }));
    let submitted;
    await page.route(endpoint + '/answers', route => {
      submitted = route.request().postDataJSON();
      return route.fulfill({ status: 201, json: stored(true) });
    });
    await page.goto(endpoint + '/page');
    await page.getByText(/Action à autoriser/).waitFor();
    const input = page.locator(template === 'page' ? 'textarea.comment' : '[name=note]');
    await input.fill('Selected comment only');
    await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
    await page.locator('textarea.authorization-text').waitFor();
    assert.deepEqual(await page.evaluate(() => window.copied), []);
    await page.getByRole('button', { name: 'Copier l’autorisation' }).click();
    const copied = await page.evaluate(() => window.copied);
    assert.equal(copied.length, 1);
    assert.ok(copied[0].includes(JSON.stringify(submitted, null, 2)));
    assert.equal(await page.locator('img').count(), 0);
    await input.fill('Changed selection');
    assert.equal(await page.locator('textarea.authorization-text').count(), 0);
  });
}

for (const template of ['page', 'briefing']) {
  test(`${template}: a pending response does not resurrect authorization after edits`, async t => {
    const page = await formPage(t, template);
    await page.route(endpoint, route => route.fulfill({ json: {
      ...question, schema: { ...question.schema, 'x-serfa-action': 'Publish selected comments on example/project PR 42' },
    } }));
    let release;
    const wait = new Promise(resolve => { release = resolve; });
    t.after(() => release());
    await page.route(endpoint + '/answers', async route => {
      await wait;
      return route.fulfill({ status: 201, json: stored(true) });
    });
    await page.goto(endpoint + '/page');
    await page.getByText(/Action à autoriser/).waitFor();
    const input = page.locator(template === 'page' ? 'textarea.comment' : '[name=note]');
    await input.fill('first choice');
    await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
    await input.fill('changed while saving');
    release();
    await page.getByText(/Réponse enregistrée/).first().waitFor();
    assert.equal(await page.locator('textarea.authorization-text').count(), 0);
  });
}

test('briefing: metadata arriving during a POST cannot introduce authorization', async t => {
  const page = await formPage(t, 'briefing');
  let releaseQuestion, releaseAnswer;
  const questionWait = new Promise(resolve => { releaseQuestion = resolve; });
  const answerWait = new Promise(resolve => { releaseAnswer = resolve; });
  t.after(() => { releaseQuestion(); releaseAnswer(); });
  await page.route(endpoint, async route => {
    await questionWait;
    return route.fulfill({ json: { ...question, schema: { ...question.schema, 'x-serfa-action': 'Publish comments' } } });
  });
  await page.route(endpoint + '/answers', async route => {
    await answerWait;
    return route.fulfill({ status: 201, json: stored(true) });
  });
  await page.goto(endpoint + '/page');
  await page.locator('[name=note]').fill('selection');
  await page.locator('#submit').click();
  releaseQuestion();
  await page.getByText(/Action à autoriser/).waitFor();
  releaseAnswer();
  await page.getByText(/Réponse enregistrée/).waitFor();
  assert.equal(await page.locator('textarea.authorization-text').count(), 0);
});

// Contract v5: a closed question still takes answers; the page says that nobody waits for them.
const closed = (reason, extra = {}) => ({ ...question, closure: {
  reason, comment: 'plus utile <img src=x onerror=alert(1)>',
  closed_at: '2026-12-21T10:00:00Z', provenance: 'account_token', ...extra } });

for (const template of ['page', 'briefing']) {
  test(`${template}: a cancelled question says so and can still be answered`, async t => {
    const page = await formPage(t, template);
    await page.route(endpoint, route => route.fulfill({ json: closed('cancelled') }));
    await page.goto(endpoint + '/page');
    await page.getByText('Archivé', { exact: true }).waitFor();
    await page.getByText('plus utile <img src=x onerror=alert(1)>').waitFor();
    await page.getByText(/Une réponse envoyée maintenant est gardée/).waitFor();
    assert.equal(await page.getByRole('link', { name: /Ouvrir/ }).count(), 0);
    assert.equal(await page.locator('img').count(), 0);
    assert.equal(await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').isEnabled(), true);
  });

  test(`${template}: a superseded question links to the one that replaces it`, async t => {
    const page = await formPage(t, template);
    await page.route(endpoint, route => route.fulfill({ json: closed('superseded', { superseded_by: 'example v2' }) }));
    await page.goto(endpoint + '/page');
    await page.getByText(/Archivé, remplacé par/).waitFor();
    const open = page.getByRole('link', { name: 'Ouvrir example v2' });
    assert.equal(await open.getAttribute('href'), '/forms/example%20v2/page');
    assert.equal(await page.getByText('Archivé', { exact: true }).count(), 0);
    assert.equal(await page.locator('img').count(), 0);
  });

  for (const valid of [true, false]) {
    test(`${template}: a ${valid ? 'valid' : 'flagged'} answer to a closed question says that nobody is told`, async t => {
      const page = await formPage(t, template);
      await page.route(endpoint, route => route.fulfill({ json: { ...closed('cancelled'),
        schema: { ...question.schema, 'x-serfa-action': 'Publier les commentaires choisis sur la PR 42 de example/project' } } }));
      await page.route(endpoint + '/answers', route => route.fulfill({ status: 201, json: stored(valid) }));
      await page.goto(endpoint + '/page');
      await page.getByText('Archivé', { exact: true }).waitFor();
      await page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').fill('quand même');
      await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
      const msg = page.getByText(/Formulaire archivé : personne n’est prévenu/);
      await msg.first().waitFor();
      const text = await msg.first().innerText();
      assert.match(text, /Réponse enregistrée/);
      if (valid) assert.doesNotMatch(text, /non conforme/);
      else assert.match(text, /non conforme au schéma :\n\/ : expected an integer/);
      // The closed question's action is no longer pending: nothing to authorize.
      assert.equal(await page.locator('textarea.authorization-text').count(), 0);
    });
  }
}
