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

// Contract v8: past a limit of the link, the person reads why, and what they entered stays.
for (const [status, code, message] of [
  [429, 'rate_limited', 'this form takes at most 30 answers a minute from its link: send yours again in 13 s'],
  [409, 'form_full', 'this form is full: it takes at most 1000 answers from its link'],
]) {
  for (const [template, note, send] of [['page', 'textarea.comment', 'form button'], ['briefing', '[name=note]', '#submit']]) {
    test(`${template} says why the link takes no more: ${code}`, async t => {
      const page = await formPage(t, template);
      await page.route(endpoint, route => route.fulfill({ json: question }));
      await page.route(endpoint + '/answers', route => route.fulfill({ status, json: { error: { code, message } } }));
      await page.goto(endpoint + '/page');
      await page.locator(note).fill('my answer');
      await page.locator(send).click();
      await page.getByRole('status').getByText(`${status} · ${message}`).waitFor();
      assert.equal(await page.locator(note).inputValue(), 'my answer');
      assert.equal(await page.locator(send).isEnabled(), true);
    });
  }
}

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

// A required question left empty: the answer leaves, serfa flags it (valid: false), and the page
// designates the question and stays filled in, for the person to complete and send again.
const other = { type: 'object', properties: { other: { type: 'string', minLength: 1 } }, required: ['other'], additionalProperties: false };
const requiring = (properties, required) => ({ ...question, answers: [], schema: { type: 'object', properties, required, additionalProperties: false } });

async function posting(t, template, form, extraErrors = []) {
  const page = await formPage(t, template);
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: form }));
  // As serfa: a comment alone is valid, an answer without a required question is kept and flagged.
  await page.route(endpoint + '/answers', route => {
    const post = route.request().postDataJSON();
    posts.push(post);
    const errors = !post.answer ? [] : [...extraErrors, ...form.schema.required.filter(key => !(key in post.answer))
      .map(key => ({ path: '', message: `"${key}" is a required property` }))];
    return route.fulfill({ status: 201, json: { ...post, valid: !errors.length, errors, created_at: '2026-01-01T00:00:00Z' } });
  });
  await page.goto(endpoint + '/page');
  // Both pages mark the required questions once they have read the form.
  await page.locator(template === 'page' ? '.req' : '.tag.required').first().waitFor({ state: 'attached' });
  return { page, posts };
}
const missing = page => page.locator('.missing').evaluateAll(all => all.map(n => n.dataset.key));
const focused = page => page.evaluate(() => document.activeElement.name);

test('page: a required question left empty is designated once the answer is stored', async t => {
  const { page, posts } = await posting(t, 'page', requiring({
    color: { title: 'Couleur', enum: ['bleu', 'rouge'] },
    size: { title: 'Taille', type: 'integer' },
    why: { title: 'Raison', type: 'string' },
    print: { title: 'Imprimer', type: 'boolean' },
    tags: { title: 'Étiquettes', type: 'array' },
    note: { type: 'string' },
  }, ['color', 'size', 'why', 'print', 'tags']));
  const send = page.getByRole('button', { name: 'Envoyer' });
  await page.locator('[data-key=note] textarea').fill('à garder');
  await send.click();
  await page.getByText('Réponse enregistrée, mais incomplète. Complète puis renvoie : Couleur (et 4 autres)', { exact: true }).waitFor();
  assert.deepEqual(await missing(page), ['color', 'size', 'why', 'print', 'tags']);
  assert.equal(await focused(page), 'f_color');
  assert.equal(await page.getByText('Il manque ta réponse à cette question.').count(), 5);
  await page.getByRole('heading', { name: 'Réponses (1)' }).waitFor();

  await page.getByLabel('rouge').check();
  assert.deepEqual(await missing(page), ['size', 'why', 'print', 'tags'], 'an answer clears its mark');
  await page.locator('[data-key=size] input').fill('0');
  await page.locator('[data-key=why] textarea').fill('   ');
  await page.locator('[data-key=print] select').selectOption('false');
  await page.locator('[data-key=tags] textarea').fill('[]');
  await send.click();
  await page.getByText('Complète puis renvoie : Raison').waitFor();
  assert.deepEqual(await missing(page), ['why'], '0, false and [] are answers, blanks are not');
  assert.equal(await page.locator('[data-key=why] textarea').evaluate(n => n === document.activeElement), true);

  await page.locator('[data-key=why] textarea').fill('lisible');
  await send.click();
  await page.getByText('Réponse enregistrée.', { exact: true }).waitFor();
  const rest = { color: 'rouge', size: 0, print: false, tags: [], note: 'à garder' };
  assert.deepEqual(posts.map(p => p.answer), [{ note: 'à garder' }, rest, { ...rest, why: 'lisible' }]);
});

test('briefing: a required question left empty is designated once the answer is stored', async t => {
  const { page, posts } = await posting(t, 'briefing', requiring({
    archi: { anyOf: [{ enum: ['retry', 'queue', 'saas'] }, other] }, delay: { type: 'integer' },
    prio: { type: 'array' }, v1: { type: 'array' }, constraints: { type: 'string' },
  }, ['archi', 'prio', 'v1', 'constraints']));
  const send = page.locator('#submit');
  await page.locator('[name=delay][value="4"]').check({ force: true });
  await send.click();
  await page.getByText('Réponse enregistrée, mais incomplète. Complète puis renvoie : Quelle architecture d’envoi ? (et 3 autres)', { exact: true }).waitFor();
  assert.deepEqual(await missing(page), ['archi', 'prio', 'v1', 'constraints']);
  assert.equal(await focused(page), 'archi');

  await page.locator('[name=archi][value=saas]').check();
  assert.deepEqual(await missing(page), ['prio', 'v1', 'constraints'], 'an answer clears its mark');
  await page.locator('[name=v1][value=dlq]').check();
  await page.locator('[name=constraints]').fill('aucune');
  await send.click();
  await page.getByText(/Complète puis renvoie : Classe ces critères[^(]*$/).waitFor();
  // The order shown may be the right one: keeping it is an answer, without moving anything.
  const keep = page.getByRole('button', { name: 'Garder cet ordre' });
  assert.equal(await keep.evaluate(n => n === document.activeElement), true);
  await keep.click();
  assert.deepEqual(await missing(page), []);

  await send.click();
  await page.getByText(/✓ Réponse enregistrée/).waitFor();
  const rest = { archi: 'saas', delay: 4, v1: ['dlq'], constraints: 'aucune' };
  assert.deepEqual(posts.map(p => p.answer), [{ delay: 4 }, rest, { ...rest, prio: ['rel', 'lat', 'ops', 'cost'] }]);
});

test('briefing: a required question that is hidden is not designated', async t => {
  const { page } = await posting(t, 'briefing', requiring({ archi: {}, store: {}, constraints: {} }, ['store', 'constraints']));
  await page.locator('[name=archi][value=saas]').check();
  await page.locator('#submit').click();
  await page.getByText(/Complète puis renvoie/).waitFor();
  assert.deepEqual(await missing(page), ['constraints']);
  assert.match(await page.locator('#status').innerText(), /"store" is a required property/, 'the other errors are shown');
});

test('briefing: « Autre » answers a required question with its text only', async t => {
  const { page, posts } = await posting(t, 'briefing', requiring({
    archi: { anyOf: [{ enum: ['retry', 'queue', 'saas'] }, other] },
  }, ['archi']));
  await page.locator('[name=archi][value=__other]').check();
  await page.locator('[name=note]').fill('voir plus bas');
  await page.locator('#submit').click();
  await page.getByText('Précise « Autre » : Quelle architecture d’envoi ?').waitFor();
  assert.deepEqual(await missing(page), ['archi']);
  assert.equal(await focused(page), 'archi:other');
  assert.deepEqual(posts, []);
  await page.locator('[name="archi:other"]').fill('deux files');
  assert.deepEqual(await missing(page), []);
  await page.locator('#submit').click();
  await page.getByText(/✓ Réponse enregistrée/).waitFor();
  assert.deepEqual(posts, [{ answer: { archi: { other: 'deux files' } }, comment: 'voir plus bas' }]);
});

for (const template of ['page', 'briefing']) {
  const send = page => page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
  const comment = page => page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').last();

  test(`${template}: a comment alone is a valid answer to required questions`, async t => {
    const { page, posts } = await posting(t, template, requiring({ archi: { enum: ['retry', 'queue'] } }, ['archi']));
    await send(page);
    await page.getByText(/Rien à envoyer\. Réponds d’abord à : /).waitFor();
    assert.deepEqual(await missing(page), ['archi']);
    assert.deepEqual(posts, []);
    await comment(page).fill('je ne peux pas trancher');
    await send(page);
    await page.getByText(/Réponse enregistrée/).first().waitFor();
    assert.equal(await page.getByText(/incomplète/).count(), 0);
    assert.deepEqual(posts, [{ comment: 'je ne peux pas trancher' }]);
  });

  test(`${template}: a complete form leaves once, and an incomplete one shows its other errors`, async t => {
    const form = requiring({ archi: { enum: ['retry', 'queue'] }, constraints: { type: 'string', maxLength: 3 } }, ['archi']);
    const { page, posts } = await posting(t, template, form, [{ path: '/constraints', message: 'is too long' }]);
    await page.locator(template === 'page' ? '[data-key=constraints] input' : '[name=constraints]').fill('trop');
    await send(page);
    await page.getByText(/mais incomplète\. Complète puis renvoie : .*\n\/constraints : is too long$/).waitFor();
    assert.equal(await page.getByText(/required property/).count(), 0, 'the mark says it better');
    assert.equal(posts.length, 1);

    const complete = await posting(t, template, form);
    await complete.page.locator('input[type=radio]').first().check();
    await send(complete.page);
    await complete.page.getByText(/Réponse enregistrée/).first().waitFor();
    assert.deepEqual(complete.posts, [{ answer: { archi: 'retry' }, comment: '' }]);
    assert.deepEqual(await missing(complete.page), []);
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

// Once answered, the form leaves for the dashboard, which confirms the answer: only in a browser
// that holds the dashboard key, and only when nothing is left to read or copy on the form page.
const dashboard = fileURLToPath(new URL('../../src/dashboard.html', import.meta.url));
async function answering(t, template, { key = 'k', valid = true, ...extra } = {}) {
  const page = await formPage(t, template);
  const form = { ...question, id: 'example', ...extra, schema: { title: 'Couleur', ...question.schema, ...extra.schema } };
  await page.route('http://localhost/', route => route.fulfill({ path: dashboard, contentType: 'text/html' }));
  await page.route('http://localhost/forms', route => route.fulfill({ json: [
    { ...form, page_url: endpoint + '/page', answers: [{ comment: 'ok', valid, created_at: '2026-01-02T00:00:00Z' }] }] }));
  await page.route(endpoint, route => route.fulfill({ json: form }));
  await page.route(endpoint + '/answers', route => route.fulfill({ status: 201, json: stored(valid) }));
  if (key) await page.addInitScript(key => localStorage.setItem('serfa_dashboard_key', key), key);
  await page.goto(endpoint + '/page');
  if (template === 'briefing') await page.locator('#qid', { hasText: 'example' }).waitFor();
  await page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').fill('ok');
  await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
  return page;
}

for (const template of ['page', 'briefing']) {
  test(`${template}: a valid answer goes back to the dashboard, which confirms it`, async t => {
    const page = await answering(t, template);
    await page.getByText('Réponse à « Couleur » enregistrée.').waitFor();
    assert.equal(page.url(), 'http://localhost/', 'the fragment leaves the address');
  });

  for (const [why, options] of [
    ['without the dashboard key', { key: null }],
    ['when the answer is flagged', { valid: false }],
    ['when the form is closed', { closure: { reason: 'cancelled', closed_at: '2026-01-01T00:00:00Z' } }],
    ['when an authorization is left to copy', { schema: { 'x-serfa-action': 'Publier' } }],
  ]) {
    test(`${template}: the person stays on the form ${why}`, async t => {
      const page = await answering(t, template, options);
      await page.getByText(/Réponse enregistrée/).first().waitFor();
      await page.waitForTimeout(300);
      assert.equal(page.url(), endpoint + '/page');
    });
  }
}
