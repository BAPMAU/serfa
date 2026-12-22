// The status of a dashboard row is the last answer's (docs/dashboard.md, « Question row », #78),
// and so is its place: a question stays in the inbox until its last answer is valid.
// The page's own script runs in a vm with a stand-in document: no browser to start.
// A comment-only answer arrives `valid: true` (server/tests/contract.rs), so it shows « répondue ».
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

test('the dashboard renders the status of the last answer, and keeps unanswered questions in the inbox', async () => {
  const html = await readFile(new URL('../src/dashboard.html', import.meta.url), 'utf8');
  // The checked-in template has one inline script with literal delimiters.
  const openingParts = html.split('<script>');
  assert.equal(openingParts.length, 2, 'expected one opening script tag in dashboard.html');
  const closingParts = openingParts[1].split('</script>');
  assert.equal(closingParts.length, 2, 'expected one closing script tag after the opening tag');
  const [script] = closingParts;

  // Just enough DOM for the script to start and for row() to build its elements.
  const document = {
    getElementById: () => ({ replaceChildren() {} }),
    createElement: () => ({ dataset: {}, append(...children) { this.children = children; } }),
  };
  const { row, todo } = runInNewContext(script + '\n({ row, todo })', {
    document, URLSearchParams, location: { hash: '' },
    localStorage: { getItem: () => null }, addEventListener() {},
  });
  const question = { id: 'status', schema: { type: 'integer' }, answers: [], created_at: new Date().toISOString() };
  for (const [answer, expected, inbox] of [
    [null, 'en attente', true],
    [{ answer: 1, valid: true }, 'répondue', false],
    [{ answer: false, valid: false }, 'non conforme', true],
    [{ comment: 'précision', valid: true }, 'répondue', false],
  ]) {
    if (answer) question.answers.push(answer);
    const body = row(question).children.find(child => child.className === 'body');
    const meta = body.children.find(child => child.className === 'meta');
    assert.equal(meta.children[0].textContent, expected);
    assert.equal(todo(question), inbox, expected);
  }
});

// Contract v5: a closed question leaves the inbox and the answered tab for « Fermées », says why,
// flags a late answer, and dates from its closure: a late answer does not move it (#161).
test('a closed question leaves the inbox, says why, and flags a late answer', async () => {
  const html = await readFile(new URL('../src/dashboard.html', import.meta.url), 'utf8');
  const [script] = html.split('<script>')[1].split('</script>');
  const document = {
    getElementById: () => ({ replaceChildren() {} }),
    createElement: () => ({ dataset: {}, append(...children) { this.children = children; } }),
  };
  const { row, todo, closed, when, views } = runInNewContext(script + '\n({ row, todo, closed, when, views })', {
    document, URLSearchParams, location: { hash: '' },
    localStorage: { getItem: () => null }, addEventListener() {},
  });
  const tab = name => views.find(([id]) => id === name)[2];
  const meta = q => row(q).children.find(c => c.className === 'body').children.find(c => c.className === 'meta');
  const texts = q => meta(q).children.map(c => typeof c === 'string' ? c : c.textContent);

  const closure = { reason: 'cancelled', comment: 'plus utile', closed_at: '2026-12-01T10:00:00Z', provenance: 'dashboard_key' };
  const late = { answer: 1, valid: true, late: true, created_at: '2026-12-02T10:00:00Z' };
  const q = { id: 'old', schema: {}, created_at: '2026-11-30T10:00:00Z', answers: [late], closure };
  assert.equal(todo(q), false);
  assert.equal(closed(q), true);
  assert.deepEqual(['todo', 'done', 'closed', 'all'].map(v => tab(v)(q)), [false, false, true, true]);
  assert.equal(when(q), closure.closed_at, 'a late answer does not move a closed question');
  assert.equal(texts(q)[0], 'annulée');
  assert.ok(texts(q).includes('tardive'));
  assert.match(texts(q).at(-1), /« plus utile »/);
  // A closed question has no checkbox nor « Plus d’actualité »: a closure is final.
  const kids = row(q).children;
  assert.ok(!kids.some(c => c.type === 'checkbox' || c.textContent === 'Plus d’actualité'));

  const superseded = { ...q, answers: [], closure: { ...closure, reason: 'superseded', superseded_by: 'v2', comment: undefined } };
  assert.deepEqual(texts(superseded).slice(0, 3), ['remplacée par', ' → ', 'v2']);
  assert.ok(!texts(superseded).includes('tardive'));

  const open = { id: 'new', schema: {}, created_at: '2026-12-01T10:00:00Z', answers: [] };
  assert.deepEqual(['todo', 'done', 'closed'].map(v => tab(v)(open)), [true, false, false]);
  const openKids = row(open).children;
  assert.ok(openKids.some(c => c.type === 'checkbox'));
  assert.ok(openKids.some(c => c.textContent === 'Plus d’actualité'));
});
