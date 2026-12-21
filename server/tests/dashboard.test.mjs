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
