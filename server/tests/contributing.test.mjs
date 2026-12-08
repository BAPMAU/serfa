// CONTRIBUTING.md lists the commands of the CI jobs, for a clone without CadencR (#96).
// A copied list drifts: each `run`
// of the workflows must appear in it as one line, a step with a working-directory as
// `(cd DIR && CMD && …)`.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

const root = new URL('../../', import.meta.url);

// Just enough YAML for our workflows: list items, `run:` (inline or `|`), `working-directory:`.
function commands(yaml) {
  const steps = [];
  let step = null;
  let block = null;
  for (const line of yaml.split('\n')) {
    const indent = line.search(/\S/);
    if (block) {
      if (indent === -1) continue;
      if (indent > block) { step.run.push(line.trim()); continue; }
      block = null;
    }
    const item = line.match(/^(\s*)- (.*)$/);
    if (item) steps.push(step = { run: [], dir: null });
    const pair = (item ? item[2] : line.trim()).match(/^(run|working-directory):\s*(.*)$/);
    if (!pair || !step) continue;
    if (pair[1] === 'working-directory') step.dir = pair[2];
    else if (pair[2] === '|') block = item ? item[1].length + 2 : indent;
    else step.run.push(pair[2]);
  }
  return steps
    .filter(s => s.run.length)
    .flatMap(s => (s.dir ? [`(cd ${s.dir} && ${s.run.join(' && ')})`] : s.run));
}

test('CONTRIBUTING.md lists every command the workflows run', async () => {
  const contributing = await readFile(new URL('CONTRIBUTING.md', root), 'utf8');
  const lines = new Set(contributing.split('\n').map(l => l.trim()));
  for (const workflow of ['ci.yml', 'dependency-audit.yml']) {
    const yaml = await readFile(new URL(`.github/workflows/${workflow}`, root), 'utf8');
    const found = commands(yaml);
    assert.ok(found.length > 0, `no run step read in ${workflow}`);
    for (const command of found) {
      assert.ok(lines.has(command), `${workflow} runs « ${command} », missing from CONTRIBUTING.md`);
    }
  }
});
