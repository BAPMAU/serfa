import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';
import { pale } from './contrast.mjs';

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

test('generic form confirms a valid answer and retries history without reposting', async t => {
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
    return route.fulfill({ status: 201, json: stored(true) });
  });
  await page.goto(endpoint + '/page');
  await page.locator('textarea.comment').fill('answer');
  // Two submit events in the same turn, before the first POST can resolve.
  await page.locator('form').evaluate(form => { form.requestSubmit(); form.requestSubmit(); });
  try {
    await page.getByText('Answer saved.').waitFor();
    assert.equal(writes, 1);
  } finally {
    failHistory();
  }
  await page.getByRole('button', { name: 'Refresh the history' }).click();
  await page.getByRole('button', { name: 'Send' }).waitFor();
  assert.equal(reads, 3);
  assert.equal(writes, 1);
});

// serfa keeps a flagged answer. The person corrects what is wrong, without typing the rest again.
test('page: a flagged answer keeps the entries, and marks the faulty questions by their title', async t => {
  const page = await formPage(t, 'page');
  const schema = { type: 'object', required: ['code'], properties: {
    name: { title: 'Prénom', type: 'string', maxLength: 100 },
    code: { title: 'Code postal', type: 'string', maxLength: 100 },
    size: { title: 'Taille', enum: ['petite', 'grande'] },
    'a/b': { type: 'array' },
  } };
  const flagged = [
    { path: '/code', message: '"abc" does not match "^[0-9]{5}$"' },
    { path: '/code', message: '"abc" is shorter than 5 characters' },
    { path: '/a~1b/0', message: '1 is not of type "string"' },
    { path: '', message: 'something else' },
  ];
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: { ...question, answers: [], schema } }));
  await page.route(endpoint + '/answers', route => {
    const post = route.request().postDataJSON();
    posts.push(post);
    const errors = posts.length === 1 ? flagged : [];
    return route.fulfill({ status: 201, json: { ...post, valid: !errors.length, errors, created_at: '2026-01-01T00:00:00Z' } });
  });
  await page.goto(endpoint + '/page');
  await page.locator('[data-key=name] input').fill('Ada');
  await page.locator('[data-key=code] input').fill('abc');
  await page.getByLabel('grande').check();
  await page.locator('[data-key="a/b"] textarea').fill('[1]');
  await page.locator('form > .field > textarea.comment').fill('à garder');
  await page.locator('form').evaluate(form => { form.requestSubmit(); form.requestSubmit(); });
  await page.getByRole('status').getByText('Answer saved, but it does not match the schema. Correct it, then send it again: '
    + 'Code postal (and 1 more)\n/: something else', { exact: true }).waitFor();
  for (const why of [/does not match "/, /is shorter than 5/, /^\/0: 1 is not of type "string"$/])
    assert.equal(await page.locator('form').getByText(why).count(), 1, 'an error is said once, beside its question');
  assert.equal(posts.length, 1);
  assert.deepEqual(await missing(page), ['code', 'a/b']);
  const code = page.locator('[data-key=code] input');
  assert.equal(await code.evaluate(n => n === document.activeElement), true);
  assert.equal(await code.getAttribute('aria-invalid'), 'true');
  assert.match(await code.evaluate(n => document.getElementById(n.getAttribute('aria-describedby')).textContent),
    /does not match .*\n.*is shorter than 5 characters$/);
  await page.getByRole('heading', { name: 'Answers (1)' }).waitFor();

  await code.fill('75011');
  assert.deepEqual(await missing(page), ['a/b'], 'an edit clears the mark of its question');
  assert.equal(await code.getAttribute('aria-invalid'), null);
  await page.locator('[data-key="a/b"] textarea').fill('["1"]');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText('Answer saved.', { exact: true }).waitFor();
  assert.deepEqual(posts[1], { answer: { name: 'Ada', code: '75011', size: 'grande', 'a/b': ['1'] }, comment: 'à garder' });
});

test('page: a flagged answer to a schema that is not an object keeps the entry', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ json: { ...question, answers: [], schema: { type: 'integer' } } }));
  await page.route(endpoint + '/answers', route => route.fulfill({ status: 201, json: stored(false) }));
  await page.goto(endpoint + '/page');
  await page.getByLabel('Answer (JSON)').fill('"x"');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText(/does not match the schema\. Correct it, then send it again: Answer \(JSON\)$/).waitFor();
  assert.equal(await page.getByText('expected an integer', { exact: true }).count(), 1);
  assert.equal(await page.getByLabel('Answer (JSON)').inputValue(), '"x"');
  assert.equal(await page.locator('.missing').count(), 1);
});

test('page: each question is named by its title, and a choice belongs to its group', async t => {
  const { page } = await posting(t, 'page', requiring({
    color: { title: 'Couleur', enum: ['bleu', 'rouge'] },
    size: { title: 'Taille', type: 'integer' },
    why: { title: 'Raison', type: 'string' },
    print: { title: 'Imprimer', type: 'boolean' },
    tags: { title: 'Étiquettes', type: 'array' },
    'two words': { type: 'string', maxLength: 10 },
  }, ['color']));
  for (const [role, name] of [['spinbutton', 'Taille'], ['textbox', 'Raison'], ['combobox', 'Imprimer'],
    ['textbox', 'Étiquettes'], ['textbox', 'two words'], ['textbox', 'Comment']]) {
    assert.equal(await page.getByRole(role, { name, exact: true }).count(), 1, name);
    assert.equal(await page.getByLabel(name, { exact: true }).count(), 1, name);
  }
  const group = page.getByRole('radiogroup', { name: 'Couleur' });
  assert.equal(await group.getByRole('radio', { name: 'rouge' }).count(), 1);
  await page.locator('label', { hasText: 'Taille' }).click();
  assert.equal(await page.getByLabel('Taille').evaluate(n => n === document.activeElement), true);
});

// The language of a form is unknown (`lang=""`): a screen reader does not read it with an English voice.
test('page: what the form says is in no declared language, and the interface is in English', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ json: { ...closed('cancelled'), answers: [
    { answer: { size: 'grande' }, comment: 'merci', valid: true, created_at: '2026-01-01T00:00:00Z' }],
  schema: { type: 'object', title: 'Quel logo ?', description: 'Pour le site.', 'x-serfa-action': 'Publier le logo', required: ['size'],
    properties: { size: { title: 'Taille', description: 'En bas de page.', enum: ['petite', 'grande'] }, print: { title: 'Imprimer', type: 'boolean' } } } } }));
  await page.goto(endpoint + '/page');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText(/Nothing to send/).waitFor();
  // The language of the closest element that declares one, for each text on the page.
  const lang = await page.evaluate(() => {
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT), langs = {};
    while (walk.nextNode()) if (walk.currentNode.data.trim() && !walk.currentNode.parentElement.closest('script'))
      langs[walk.currentNode.data.trim()] = walk.currentNode.parentElement.closest('[lang]').lang;
    return langs;
  });
  for (const text of ['Quel logo ?', 'Pour le site.', 'Publier le logo', 'Taille', 'En bas de page.', 'petite', 'grande', 'Imprimer',
    'plus utile <img src=x onerror=alert(1)>', 'merci', '{\n  "size": "grande"\n}']) assert.equal(lang[text], '', text);
  for (const text of ['Send', 'Comment', 'yes', 'Archived', 'Answers (1)', 'Your answer to this question is missing.',
    'Nothing to send. Answer this first:', 'Action to authorize in the chat:']) assert.equal(lang[text], 'en', text);
});

test('generic form reports an uncertain outcome after an interrupted POST', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => route.abort());
  await page.goto(endpoint + '/page');
  await page.locator('textarea.comment').fill('answer');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText(/Your answer may not be saved/).waitFor();
  assert.equal(await page.getByRole('button', { name: 'Send' }).isEnabled(), true);
});

test('generic form shows a refused POST with its details and lets the person resend', async t => {
  const page = await formPage(t, 'page');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => route.fulfill({ status: 400, json: { error: {
    code: 'request_invalid', message: 'comment refused', details: [{ path: '/comment', message: 'too long' }] } } }));
  await page.goto(endpoint + '/page');
  await page.locator('textarea.comment').fill('answer');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText('400 · comment refused\n/comment: too long').waitFor();
  assert.equal(await page.getByRole('button', { name: 'Send' }).isEnabled(), true);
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
      assert.match(status, outcome === 'valid' ? /✓ Answer saved/ : /does not match the schema/);
      assert.equal(await copy.isVisible(), false);
    }
  });
}

test('briefing: "Other" answers {other}, and is asked for its text first', async t => {
  const page = await formPage(t, 'briefing');
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => {
    posts.push(route.request().postDataJSON());
    return route.fulfill({ status: 201, json: stored(true) });
  });
  await page.goto(endpoint + '/page');
  assert.equal(await page.title(), 'Email sending: out of the request path · serfa');
  const other = page.locator('[name="archi:other"]');
  assert.equal(await other.isVisible(), false);
  await page.locator('[name=archi][value=__other]').check();
  assert.match(await page.locator('#progress').innerText(), /^0 \//, 'not answered without its text');
  await page.locator('#submit').click();
  await page.getByText('Say what “Other” is: Which sending architecture?').waitFor();
  assert.equal(await other.evaluate(n => n === document.activeElement), true);
  assert.deepEqual(posts, []);

  await other.fill('  deux files  ');
  await page.locator('[name=v1][value=dlq]').check();
  await page.locator('[name=v1][value=__other]').check();
  await page.locator('[name="v1:other"]').fill('un journal');
  assert.match(await page.locator('#progress').innerText(), /^2 \//);
  await page.locator('#submit').click();
  await page.getByText(/✓ Answer saved/).waitFor();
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
  const send = page.getByRole('button', { name: 'Send' });
  await page.locator('[data-key=note] textarea').fill('à garder');
  await send.click();
  await page.getByText('Answer saved, but incomplete. Complete it, then send it again: Couleur (and 4 more)', { exact: true }).waitFor();
  assert.deepEqual(await missing(page), ['color', 'size', 'why', 'print', 'tags']);
  assert.equal(await focused(page), 'f_color');
  assert.equal(await page.getByText('Your answer to this question is missing.').count(), 5);
  await page.getByRole('heading', { name: 'Answers (1)' }).waitFor();

  await page.getByLabel('rouge').check();
  assert.deepEqual(await missing(page), ['size', 'why', 'print', 'tags'], 'an answer clears its mark');
  await page.locator('[data-key=size] input').fill('0');
  await page.locator('[data-key=why] textarea').fill('   ');
  await page.locator('[data-key=print] select').selectOption('false');
  await page.locator('[data-key=tags] textarea').fill('[]');
  await send.click();
  await page.getByText('Complete it, then send it again: Raison').waitFor();
  assert.deepEqual(await missing(page), ['why'], '0, false and [] are answers, blanks are not');
  assert.equal(await page.locator('[data-key=why] textarea').evaluate(n => n === document.activeElement), true);

  await page.locator('[data-key=why] textarea').fill('lisible');
  await send.click();
  await page.getByText('Answer saved.', { exact: true }).waitFor();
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
  await page.getByText('Answer saved, but incomplete. Complete it, then send it again: Which sending architecture? (and 3 more)', { exact: true }).waitFor();
  assert.deepEqual(await missing(page), ['archi', 'prio', 'v1', 'constraints']);
  assert.equal(await focused(page), 'archi');

  await page.locator('[name=archi][value=saas]').check();
  assert.deepEqual(await missing(page), ['prio', 'v1', 'constraints'], 'an answer clears its mark');
  await page.locator('[name=v1][value=dlq]').check();
  await page.locator('[name=constraints]').fill('aucune');
  await send.click();
  await page.getByText(/Complete it, then send it again: Rank these criteria[^(]*$/).waitFor();
  // The order shown may be the right one: keeping it is an answer, without moving anything.
  const keep = page.getByRole('button', { name: 'Keep this order' });
  assert.equal(await keep.evaluate(n => n === document.activeElement), true);
  await keep.click();
  assert.deepEqual(await missing(page), []);

  await send.click();
  await page.getByText(/✓ Answer saved/).waitFor();
  const rest = { archi: 'saas', delay: 4, v1: ['dlq'], constraints: 'aucune' };
  assert.deepEqual(posts.map(p => p.answer), [{ delay: 4 }, rest, { ...rest, prio: ['rel', 'lat', 'ops', 'cost'] }]);
});

test('briefing: a required question that is hidden is not designated', async t => {
  const { page } = await posting(t, 'briefing', requiring({ archi: {}, store: {}, constraints: {} }, ['store', 'constraints']));
  await page.locator('[name=archi][value=saas]').check();
  await page.locator('#submit').click();
  await page.getByText(/Complete it, then send it again/).waitFor();
  assert.deepEqual(await missing(page), ['constraints']);
  assert.match(await page.locator('#status').innerText(), /"store" is a required property/, 'the other errors are shown');
});

test('briefing: "Other" answers a required question with its text only', async t => {
  const { page, posts } = await posting(t, 'briefing', requiring({
    archi: { anyOf: [{ enum: ['retry', 'queue', 'saas'] }, other] },
  }, ['archi']));
  await page.locator('[name=archi][value=__other]').check();
  await page.locator('[name=note]').fill('voir plus bas');
  await page.locator('#submit').click();
  await page.getByText('Say what “Other” is: Which sending architecture?').waitFor();
  assert.deepEqual(await missing(page), ['archi']);
  assert.equal(await focused(page), 'archi:other');
  assert.deepEqual(posts, []);
  await page.locator('[name="archi:other"]').fill('deux files');
  assert.deepEqual(await missing(page), []);
  await page.locator('#submit').click();
  await page.getByText(/✓ Answer saved/).waitFor();
  assert.deepEqual(posts, [{ answer: { archi: { other: 'deux files' } }, comment: 'voir plus bas' }]);
});

for (const template of ['page', 'briefing']) {
  const send = page => page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
  const comment = page => page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').last();

  test(`${template}: a comment alone is a valid answer to required questions`, async t => {
    const { page, posts } = await posting(t, template, requiring({ archi: { enum: ['retry', 'queue'] } }, ['archi']));
    await send(page);
    await page.getByText(/Nothing to send\. Answer this first: /).waitFor();
    assert.deepEqual(await missing(page), ['archi']);
    assert.deepEqual(posts, []);
    await comment(page).fill('je ne peux pas trancher');
    await send(page);
    await page.getByText(/Answer saved/).first().waitFor();
    assert.equal(await page.getByText(/incomplete/).count(), 0);
    assert.deepEqual(posts, [{ comment: 'je ne peux pas trancher' }]);
  });

  test(`${template}: a complete form leaves once, and an incomplete one shows its other errors`, async t => {
    const form = requiring({ archi: { enum: ['retry', 'queue'] }, constraints: { type: 'string', maxLength: 3 } }, ['archi']);
    const { page, posts } = await posting(t, template, form, [{ path: '/constraints', message: 'is too long' }]);
    await page.locator(template === 'page' ? '[data-key=constraints] input' : '[name=constraints]').fill('trop');
    await send(page);
    // page.html says the error beside its question, briefing.html in its bar.
    await page.getByText(template === 'page' ? /but incomplete\. Complete it, then send it again: archi \(and 1 more\)$/
      : /but incomplete\. Complete it, then send it again: .*\n\/constraints: is too long$/).waitFor();
    assert.equal(await page.getByText(/is too long/).count(), 1);
    assert.equal(await page.getByText(/required property/).count(), 0, 'the mark says it better');
    assert.equal(posts.length, 1);

    const complete = await posting(t, template, form);
    await complete.page.locator('input[type=radio]').first().check();
    await send(complete.page);
    await complete.page.getByText(/Answer saved/).first().waitFor();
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
  await rewritten(page, html => html
    .replace(/<textarea name="constraints"[^]*?<\/textarea>/, '<input type="text" name="constraints">')
    .replace(/<div class="scale">[^]*?<\/div>/, '<input type="number" name="delay">'));
  await page.goto(endpoint + '/page');
  await page.locator('input[name=constraints]').fill('avant la réponse HTTP');
  await page.locator('input[name=delay]').fill('4');
  await page.locator('#submit').click();
  await page.getByText(/✓ Answer saved/).waitFor();
  assert.deepEqual(posts, [{ answer: { delay: 4, constraints: 'avant la réponse HTTP' }, comment: '' }]);
});

// The page as an agent may write it, with other questions than the example's.
const rewritten = (page, rewrite) => page.route(endpoint + '/page', async route => route.fulfill({ contentType: 'text/html',
  body: rewrite(await readFile(new URL('../../../skills/serfa/briefing.html', import.meta.url), 'utf8')) }));

test('briefing: Enter in the only line of text sends nothing and keeps the page', async t => {
  const page = await formPage(t, 'briefing');
  const posts = [];
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.route(endpoint + '/answers', route => { posts.push(1); return route.abort(); });
  await rewritten(page, html => html.replace(/<form id="form">[^]*?<\/form>/,
    '<form id="form"><section class="q" data-key="name"><h2><span>Your name</span></h2><input type="text" name="name"></section></form>'));
  await page.goto(endpoint + '/page');
  await page.evaluate(() => { window.kept = true; });
  await page.locator('[name=name]').fill('Ada');
  await page.locator('[name=name]').press('Enter');
  await page.waitForTimeout(300);
  assert.equal(page.url(), endpoint + '/page', 'the text stays out of the address');
  assert.equal(await page.evaluate(() => window.kept), true, 'the page is not reloaded');
  assert.equal(await page.locator('[name=name]').inputValue(), 'Ada');
  assert.deepEqual(posts, []);
});

test('briefing: each question names its choices and its fields', async t => {
  const page = await formPage(t, 'briefing');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.goto(endpoint + '/page');
  const archi = page.getByRole('radiogroup', { name: 'Which sending architecture?', exact: true });
  assert.equal(await archi.getByRole('radio').count(), 4);
  assert.equal(await page.getByRole('radiogroup', { name: 'How late can a confirmation email be?', exact: true }).getByRole('radio').count(), 5);
  assert.equal(await page.getByRole('group', { name: 'What goes into v1?', exact: true }).getByRole('checkbox').count(), 5);
  assert.equal(await page.getByRole('list', { name: 'Rank these criteria for the tradeoffs to come.', exact: true }).count(), 1);
  await archi.locator('[value=__other]').check();
  await page.locator('[data-key=archi] summary').click();
  for (const name of ['A constraint I do not see?', 'Anything else to add?', 'Which sending architecture? Other', 'Which sending architecture? Add a nuance'])
    assert.equal(await page.getByRole('textbox', { name, exact: true }).count(), 1, name);
});

test('briefing: the arrows of a ranking say what they move, and keep the focus', async t => {
  const page = await formPage(t, 'briefing');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  await page.goto(endpoint + '/page');
  const order = () => page.locator('ol.rank li').evaluateAll(all => all.map(li => li.dataset.value));
  const up = page.getByRole('button', { name: 'Move “Cost” up', exact: true });
  const down = page.getByRole('button', { name: 'Move “Cost” down', exact: true });
  await up.focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  assert.deepEqual(await order(), ['rel', 'cost', 'lat', 'ops'], 'the second press still reaches the button');
  assert.equal(await up.evaluate(n => n === document.activeElement), true);
  await down.focus();
  await page.keyboard.press('Enter');
  assert.deepEqual(await order(), ['rel', 'lat', 'cost', 'ops']);
  assert.equal(await down.evaluate(n => n === document.activeElement), true);
});

test('briefing: the bar at the bottom does not cover the field that takes the focus', async t => {
  const page = await formPage(t, 'briefing');
  await page.route(endpoint, route => route.fulfill({ json: question }));
  for (const width of [900, 390]) {
    await page.setViewportSize({ width, height: 600 });
    await page.goto(endpoint + '/page');
    const bar = (await page.locator('footer.bar').boundingBox()).y;
    let seen = 0;
    for (; seen < 60; seen++) {
      await page.keyboard.press('Tab');
      const { bottom, name, inBar } = await page.evaluate(() => {
        const n = document.activeElement, box = (n.closest('.opts:not(.cards) .opt, .scale label') ?? n).getBoundingClientRect();
        return { bottom: box.bottom, name: n.name || n.ariaLabel || n.tagName, inBar: !!n.closest('footer') };
      });
      if (inBar) break;
      assert.ok(bottom <= bar, `${name} ends at ${bottom}, the bar starts at ${bar}`);
    }
    assert.ok(seen > 10 && seen < 60, `${seen} fields`);
  }
});

for (const scheme of ['light', 'dark']) {
  for (const template of ['page', 'briefing']) {
    for (const [state, extra] of [['an archived form', { closure: { reason: 'superseded', superseded_by: 'v2', comment: 'plus utile', closed_at: '2026-01-01T00:00:00Z' } }],
      ['an action to authorize', {}]]) {
      test(`${template}, ${scheme}: every text of ${state} is readable`, async t => {
        const form = { ...requiring({ archi: { title: 'Choix', description: 'Une aide', enum: ['retry', 'queue'] }, constraints: { type: 'string' } }, ['archi']), ...extra };
        form.schema['x-serfa-action'] = 'Publier';
        const page = await formPage(t, template);
        await page.emulateMedia({ colorScheme: scheme });
        await page.route(endpoint, route => route.fulfill({ json: form }));
        const errors = [{ path: '', message: '"archi" is a required property' }];
        let valid = false;
        await page.route(endpoint + '/answers', route => route.fulfill({ status: 201,
          json: { ...route.request().postDataJSON(), valid, errors: valid ? [] : errors, created_at: '2026-01-01T00:00:00Z' } }));
        await page.goto(endpoint + '/page');
        await page.getByText('Action to authorize').waitFor();
        assert.deepEqual(await pale(page), []);
        const send = page.locator(template === 'page' ? 'button[type=submit]' : '#submit');
        await page.locator(template === 'page' ? '[data-key=constraints] textarea' : '[name=constraints]').fill('aucune');
        await send.click();
        await page.getByText('Your answer to this question is missing.').waitFor();
        assert.deepEqual(await pale(page), []);
        if (template === 'briefing') await page.locator('[name=delay]').first().check({ force: true });
        await page.locator('input[type=radio]').first().check();
        valid = true;
        await send.click();
        await page.getByText(/Answer saved(?!, but)/).first().waitFor();
        assert.deepEqual(await pale(page), []);
      });
    }
  }
}

for (const template of ['page', 'briefing']) {
  for (const valid of [true, false]) {
    test(`${template}: authorization text only follows a valid saved decision`, async t => {
      const page = await formPage(t, template);
      await page.route(endpoint, route => route.fulfill({ json: {
        ...question, schema: { ...question.schema, 'x-serfa-action': 'Publier les commentaires choisis sur la PR 42 de example/project' },
      } }));
      await page.route(endpoint + '/answers', route => route.fulfill({ status: 201, json: stored(valid) }));
      await page.goto(endpoint + '/page');
      await page.getByText(/Action to authorize/).waitFor();
      await page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').fill('Uniquement la sélection validée');
      await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
      await page.getByText(valid ? /Answer saved/ : /does not match the schema/).first().waitFor();
      const authorization = page.locator('textarea.authorization-text');
      if (valid) {
        await authorization.waitFor();
        const value = await authorization.inputValue();
        assert.match(value, /I authorize/);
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
    await page.getByText(/Action to authorize/).waitFor();
    const input = page.locator(template === 'page' ? 'textarea.comment' : '[name=note]');
    await input.fill('Selected comment only');
    await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
    await page.locator('textarea.authorization-text').waitFor();
    assert.deepEqual(await page.evaluate(() => window.copied), []);
    await page.getByRole('button', { name: 'Copy the authorization' }).click();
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
    await page.getByText(/Action to authorize/).waitFor();
    const input = page.locator(template === 'page' ? 'textarea.comment' : '[name=note]');
    await input.fill('first choice');
    await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
    await input.fill('changed while saving');
    release();
    await page.getByText(/Answer saved/).first().waitFor();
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
  await page.getByText(/Action to authorize/).waitFor();
  releaseAnswer();
  await page.getByText(/Answer saved/).waitFor();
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
    await page.getByText('Archived', { exact: true }).waitFor();
    await page.getByText('plus utile <img src=x onerror=alert(1)>').waitFor();
    await page.getByText(/An answer sent now is kept/).waitFor();
    assert.equal(await page.getByRole('link', { name: /^Open/ }).count(), 0);
    assert.equal(await page.locator('img').count(), 0);
    assert.equal(await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').isEnabled(), true);
  });

  test(`${template}: a superseded question links to the one that replaces it`, async t => {
    const page = await formPage(t, template);
    await page.route(endpoint, route => route.fulfill({ json: closed('superseded', { superseded_by: 'example v2' }) }));
    await page.goto(endpoint + '/page');
    await page.getByText(/Archived, replaced by/).waitFor();
    const open = page.getByRole('link', { name: 'Open example v2' });
    assert.equal(await open.getAttribute('href'), '/forms/example%20v2/page');
    assert.equal(await page.getByText('Archived', { exact: true }).count(), 0);
    assert.equal(await page.locator('img').count(), 0);
  });

  for (const valid of [true, false]) {
    test(`${template}: a ${valid ? 'valid' : 'flagged'} answer to a closed question says that nobody is told`, async t => {
      const page = await formPage(t, template);
      await page.route(endpoint, route => route.fulfill({ json: { ...closed('cancelled'),
        schema: { ...question.schema, 'x-serfa-action': 'Publier les commentaires choisis sur la PR 42 de example/project' } } }));
      await page.route(endpoint + '/answers', route => route.fulfill({ status: 201, json: stored(valid) }));
      await page.goto(endpoint + '/page');
      await page.getByText('Archived', { exact: true }).waitFor();
      await page.locator(template === 'page' ? 'textarea.comment' : '[name=note]').fill('quand même');
      await page.locator(template === 'page' ? 'button[type=submit]' : '#submit').click();
      const msg = page.getByText(/This form is archived: nobody is notified/);
      await msg.first().waitFor();
      const text = await msg.first().innerText();
      assert.match(text, /Answer saved/);
      if (valid) assert.doesNotMatch(text, /does not match/);
      else assert.match(text, /does not match the schema.*:\n\/: expected an integer/);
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
    await page.getByText('Answer to “Couleur” saved.').waitFor();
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
      await page.getByText(/Answer saved/).first().waitFor();
      await page.waitForTimeout(300);
      assert.equal(page.url(), endpoint + '/page');
    });
  }
}
