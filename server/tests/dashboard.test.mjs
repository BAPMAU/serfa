// The status of a dashboard row is the last answer's (docs/dashboard.md, « Une ligne », #78).
// The page's own script runs in a vm with a stand-in document: no browser to start.
// A comment-only answer arrives `valid: true` (server/tests/contract.rs), so it shows « répondue ».
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

test('the dashboard renders the status of the last answer', async () => {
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
  const row = runInNewContext(script + '\nrow', {
    document, URLSearchParams, location: { hash: '' },
    localStorage: { getItem: () => null }, addEventListener() {},
  });
  const question = { id: 'status', schema: { type: 'integer' }, answers: [], created_at: new Date().toISOString() };
  for (const [answer, expected] of [
    [null, 'en attente'],
    [{ answer: 1, valid: true }, 'répondue'],
    [{ answer: false, valid: false }, 'non conforme'],
    [{ comment: 'précision', valid: true }, 'répondue'],
  ]) {
    if (answer) question.answers.push(answer);
    const meta = row(question).children.find(child => child.className === 'meta');
    assert.equal(meta.children[0].textContent, expected);
  }
});
