// The status of a dashboard row is the last answer's (docs/dashboard.md, "Form row", #78),
// and so is its place: a question stays in the inbox until its last answer is valid.
// The page's own script runs in a vm with a stand-in document: no browser to start.
// A comment-only answer arrives `valid: true` (server/tests/contract.rs), so it shows "answered".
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
    [null, 'pending', true],
    [{ answer: 1, valid: true }, 'answered', false],
    [{ answer: false, valid: false }, 'invalid', true],
    [{ comment: 'précision', valid: true }, 'answered', false],
  ]) {
    if (answer) question.answers.push(answer);
    const body = row(question).children.find(child => child.className === 'body');
    const meta = body.children.find(child => child.className === 'meta');
    assert.equal(meta.children[0].textContent, expected);
    assert.equal(todo(question), inbox, expected);
  }
});

// Contract v5: a closed question leaves the inbox and the answered tab for "Archived", says why, and
// dates from its closure: an answer sent since does not move it. Reopened, it goes back where its answers
// put it, dated from its reopening.
test('a closed question is archived, and a reopened one goes back to its tab', async () => {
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
  const since = { answer: 1, valid: true, created_at: '2026-12-02T10:00:00Z' };
  const q = { id: 'old', schema: {}, created_at: '2026-11-30T10:00:00Z', answers: [since], closure };
  assert.equal(todo(q), false);
  assert.equal(closed(q), true);
  assert.deepEqual(['todo', 'done', 'closed', 'all'].map(v => tab(v)(q)), [false, false, true, true]);
  assert.equal(when(q), closure.closed_at, 'an answer does not move a closed question');
  assert.deepEqual(texts(q).slice(0, 3), ['answered', ' ', 'archived']);
  // Only a last answer that is valid counts.
  for (const answers of [[], [since, { ...since, valid: false }]]) assert.equal(texts({ ...q, answers })[0], 'archived');
  assert.match(texts(q).at(-1), /· archived \d+ d ago /);
  assert.match(texts(q).at(-1), /“plus utile”/);
  // A closed question can only reopen: no checkbox, no "Archive".
  const all = n => [n, ...(n.children ?? []).flatMap(all)];
  const kids = all(row(q));
  assert.ok(!kids.some(c => c.type === 'checkbox' || c.textContent === 'Archive'));
  assert.ok(kids.some(c => c.textContent === 'Reopen'));

  // The link shows whatever the state: it says nothing of it.
  const links = [{ id: 'v2', relation: 'superseded_by', state: 'open' }, { id: 'v0', relation: 'follows', state: 'open' }];
  const superseded = { ...q, answers: [], links, closure: { ...closure, reason: 'superseded', superseded_by: 'v2', comment: undefined } };
  assert.deepEqual(texts(superseded).slice(0, 3), ['archived', ' · replaced by → ', 'v2']);
  const { closure: _, ...reopened } = { ...superseded, reopened_at: '2026-12-03T10:00:00Z' };
  assert.deepEqual(texts(reopened).slice(0, 3), ['pending', ' · replaced by → ', 'v2']);
  assert.match(texts(reopened).at(-1), /· reopened \d+ d ago /);
  assert.deepEqual(['todo', 'done', 'closed'].map(v => tab(v)(reopened)), [true, false, false]);
  assert.equal(when(reopened), reopened.reopened_at);
  // Answered while it was closed: answered. An answer since the reopening dates it.
  assert.deepEqual(['todo', 'done', 'closed'].map(v => tab(v)({ ...reopened, answers: [since] })), [false, true, false]);
  assert.equal(when({ ...reopened, answers: [since] }), reopened.reopened_at);
  const newer = { ...since, created_at: '2026-12-04T10:00:00Z' };
  assert.equal(when({ ...reopened, answers: [since, newer] }), newer.created_at);

  const open = { id: 'new', schema: {}, created_at: '2026-12-01T10:00:00Z', answers: [] };
  assert.deepEqual(['todo', 'done', 'closed'].map(v => tab(v)(open)), [true, false, false]);
  const openKids = all(row(open));
  assert.ok(openKids.some(c => c.type === 'checkbox'));
  assert.ok(openKids.some(c => c.textContent === 'Archive'));
  assert.ok(!openKids.some(c => c.textContent === 'Reopen'));
});

// `serfa list` writes the state of each form by the same rule (`Question::state`, server/src/cli/text.rs):
// both pass the cases of states.json.
test('the tabs follow the states of serfa list', async () => {
  const html = await readFile(new URL('../src/dashboard.html', import.meta.url), 'utf8');
  const [script] = html.split('<script>')[1].split('</script>');
  const views = runInNewContext(script + '\nviews', {
    document: { getElementById: () => ({ replaceChildren() {} }), createElement: () => ({ append() {} }) },
    URLSearchParams, location: { hash: '' }, localStorage: { getItem: () => null }, addEventListener() {},
  });
  const tabs = { pending: 'todo', answered: 'done', closed: 'closed' };
  const cases = JSON.parse(await readFile(new URL('states.json', import.meta.url), 'utf8'));
  for (const { name, state, form } of cases) {
    const shown = views.filter(([id, , keep]) => id !== 'all' && keep(form)).map(([id]) => id);
    assert.deepEqual([...shown], [tabs[state]], name);
  }
});
