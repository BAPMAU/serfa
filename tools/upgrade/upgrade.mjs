#!/usr/bin/env node
// Try the update from a published serfa to this one, before a release.
//
//     node tools/upgrade/upgrade.mjs [--from REF] [--to REF]
//     node tools/upgrade/upgrade.mjs --from-binary FILE --from-skill DIR [--to REF]
//
//   --from         the version to update from, a tag or a commit; by default the
//                  latest published release
//   --from-binary  a prerelease, by its program, with the skills/serfa folder
//   --from-skill   it came with, for its example pages
//   --to           the version to update to, HEAD by default
//
// The old version makes forms, answers, pages and a copy of the database. The new
// one takes over the same data, then the old one comes back, and last is updated
// again with a public address. Prints one line per check, and exits with 1 if one
// failed: a regression, or a break that the release notes must announce. A `known`
// line is a break they announce already. A step the old version has no command for
// is skipped.
//
// Each REF is built in release from its own copy, kept in target/upgrade/:
// uncommitted changes are not tried. Needs git, cargo, Google Chrome, and
// playwright-core: (cd server/tests/browser && npm ci).
//
// The servers are disposable: a free port, never the 7777 of an installed serfa,
// and a temporary --data and HOME. Unless all passes, their folder is kept, and
// named at the end, however the script ends.

import assert from 'node:assert/strict';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { appendFileSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual, parseArgs, promisify } from 'node:util';

const ROOT = fileURLToPath(new URL('../../', import.meta.url));
const INSTALLED = 7777;
const PUBLIC = 'https://serfa.example'; // a reserved name: it leads nowhere, and nothing opens it
const { chromium } = createRequire(join(ROOT, 'server/tests/browser/'))('playwright-core');

const { values: options } = parseArgs({ options: {
  from: { type: 'string' }, 'from-binary': { type: 'string' }, 'from-skill': { type: 'string' },
  to: { type: 'string', default: 'HEAD' },
} });
if (!options['from-binary'] !== !options['from-skill']) throw new Error('--from-binary and --from-skill go together');
if (options.from && options['from-binary']) throw new Error('--from or --from-binary, not both');

const dir = mkdtempSync(join(tmpdir(), 'serfa-upgrade-'));
const file = name => join(dir, name);
let server;
process.on('exit', () => {
  server?.kill();
  if (existsSync(dir)) console.log(`\nkept in ${dir}: ${readdirSync(dir).join(' ')}\nto delete it: rm -rf '${dir}'`);
});
for (const [signal, code] of [['SIGHUP', 129], ['SIGINT', 130], ['SIGTERM', 143]]) process.on(signal, () => process.exit(code));

async function latestRelease() {
  const reply = await fetch('https://github.com/BAPMAU/serfa/releases/latest', { redirect: 'manual' });
  const tag = reply.headers.get('location')?.match(/\/releases\/tag\/(.+)$/)?.[1];
  if (!tag) throw new Error(`no latest release: GitHub answered ${reply.status}`);
  return tag;
}

const git = (...args) => execFileSync('git', ['-C', ROOT, ...args], { encoding: 'utf8' }).trim();

async function compile(commit, kept) {
  const tmp = mkdtempSync(file('build-'));
  const source = join(tmp, 'source');
  mkdirSync(source);
  git('archive', '--output', join(tmp, 'source.tar'), commit);
  execFileSync('tar', ['-xf', join(tmp, 'source.tar'), '-C', source]);
  // A target of its own: the archive dates every file to its commit, so cargo
  // could take another commit's build for fresh.
  await promisify(execFile)('cargo', ['build', '--quiet', '--release', '--locked', '--package', 'serfa'],
    { cwd: source, env: { ...process.env, CARGO_TARGET_DIR: join(tmp, 'target') } });
  const partial = `${kept}.${process.pid}`;
  cpSync(join(source, 'skills/serfa'), join(partial, 'skill'), { recursive: true });
  copyFileSync(join(tmp, 'target/release/serfa'), join(partial, 'serfa'));
  // Two trials may take over an abandoned lock at the same instant, and both build.
  if (existsSync(kept)) rmSync(partial, { recursive: true });
  else renameSync(partial, kept);
  rmSync(tmp, { recursive: true });
}

// The lock holds the pid of its trial. A trial that died leaves its lock behind.
function abandoned(lock) {
  let pid;
  try { pid = Number(readFileSync(lock, 'utf8')); } catch { return false; } // released just now
  try { process.kill(pid, 0); } catch (error) { return error.code === 'ESRCH'; }
  return false;
}

// Trials side by side, or two refs that name one commit, share one build.
async function build(ref) {
  const commit = git('rev-parse', '--verify', '--end-of-options', ref + '^{commit}');
  const kept = join(ROOT, 'target/upgrade', commit);
  const lock = `${kept}.lock`;
  mkdirSync(dirname(kept), { recursive: true });
  for (let waiting = false; !existsSync(kept);) {
    try {
      writeFileSync(lock, String(process.pid), { flag: 'wx' });
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
      if (abandoned(lock)) rmSync(lock, { force: true });
      else {
        if (!waiting) console.error(`waiting for the build of ${ref} (${commit.slice(0, 7)}), locked by ${lock}`);
        waiting = true;
        await sleep(500);
      }
      continue;
    }
    try {
      if (existsSync(kept)) break; // built just before the lock was free
      console.error(`building ${ref} (${commit.slice(0, 7)})`);
      await compile(commit, kept);
    } finally {
      rmSync(lock, { force: true });
    }
  }
  return { name: `${ref} (${commit.slice(0, 7)})`, binary: join(kept, 'serfa'), skill: join(kept, 'skill') };
}

const given = options['from-binary'];
const refs = given ? [options.to] : [options.to, options.from ?? await latestRelease()];
const [to, from = { name: given, binary: resolve(given), skill: resolve(options['from-skill']) }] =
  await Promise.all(refs.map(build));

const HOME = file('home');
const db = file('data/serfa.db');
mkdirSync(HOME);
mkdirSync(file('data'));
const { SERFA_ADDR, ...inherited } = process.env;
const env = { ...inherited, HOME };

const port = await new Promise((done, fail) => {
  const probe = createServer().on('error', fail).listen(0, '127.0.0.1', () => {
    const { port } = probe.address();
    probe.close(() => done(port));
  });
});
assert.notEqual(port, INSTALLED);
const addr = `127.0.0.1:${port}`;

let log;

async function start(version, ...args) {
  log = '';
  server = spawn(version.binary, ['serve', '--addr', addr, '--data', db, ...args], { env });
  for (const out of [server.stdout, server.stderr]) out.on('data', chunk => {
    log += chunk;
    appendFileSync(file('server.log'), chunk);
  });
  // The system may check a new binary for a while at its first launch.
  for (const end = Date.now() + 120_000; Date.now() < end; await sleep(100)) {
    if (server.exitCode !== null) break;
    if (await fetch(`http://${addr}/`).catch(() => null)) return;
  }
  throw new Error(`${version.name} does not start: ${log}`);
}

async function stop() {
  const gone = new Promise(done => server.once('exit', done));
  server.kill('SIGTERM');
  if (await Promise.race([gone, sleep(10_000, 'late', { ref: false })]) === 'late') throw new Error('the server does not stop');
}

// `code` and the text of the command, whether it succeeds or not.
const run = (version, ...args) => runOffline(version, ...args, '--addr', addr);
// The same for a command that contacts no server, and refuses --addr.
function runOffline(version, ...args) {
  try {
    const out = execFileSync(version.binary, [...args, '--data', db],
      { env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 120_000 });
    return { code: 0, out: out.trim() };
  } catch (error) {
    if (error.status == null) throw error;
    return { code: error.status, out: (error.stderr || error.stdout).trim() };
  }
}
function serfa(version, ...args) {
  const { code, out } = run(version, ...args);
  assert.equal(code, 0, `serfa ${args[0]} exits with ${code}: ${out}`);
  return out;
}

let failed = 0;
async function check(what, step, passed = 'ok') {
  try {
    const detail = await step();
    console.log(`${passed.padEnd(6)}${what}${detail ? `: ${detail}` : ''}`);
  } catch (error) {
    failed++;
    console.log(`FAIL  ${what}: ${error.message.split('\n')[0].replaceAll(dir, '')}`);
  }
}

// Everything a person or an agent can read back.
const snapshot = version => ({
  forms: Object.fromEntries(JSON.parse(serfa(version, 'list', '--json')).map(form => [form.id, form])),
  pages: JSON.parse(serfa(version, 'pages', '--json')),
  token: readFileSync(file('data/token'), 'utf8'),
});
// Where `now` lost or changed something of `before`. What it adds is fine.
function changes(before, now, path = '') {
  if (before === null || typeof before !== 'object') return isDeepStrictEqual(before, now) ? [] : [path];
  if (now === null || typeof now !== 'object') return [path];
  if (Array.isArray(before) && before.length !== now.length) return [`${path}/length`];
  return Object.keys(before).flatMap(key => changes(before[key], now[key], `${path}/${key}`));
}
function same(before, now) {
  const paths = changes(before, now);
  assert.ok(!paths.length, `changed or lost: ${paths.join(' ')}`);
  const forms = Object.values(before.forms);
  return `${forms.length} forms, ${forms.flatMap(form => form.answers).length} answers, ${before.pages.length} standalone pages`;
}

const schema = file('schema.json');
writeFileSync(schema, JSON.stringify({ type: 'object', title: 'Color', required: ['color'], additionalProperties: false,
  properties: { color: { enum: ['red', 'blue'] } } }));
const ask = (version, id, ...args) => serfa(version, 'ask', id, '--schema', schema, ...args);
const linkIn = out => out.match(/http\S+/)[0];

const browser = await chromium.launch({ channel: 'chrome' });
async function open(url) {
  const page = await (await browser.newContext()).newPage(); // no cookie of another page
  page.setDefaultTimeout(10_000);
  await page.goto(url);
  return page;
}
// Picks a value on the page and sends it. The server says whether the answer is there.
async function send(version, id, page, value) {
  const answers = () => JSON.parse(serfa(version, 'show', id, '--json')).answers;
  const before = answers().length;
  await page.locator(`input[value=${value}]`).or(page.getByLabel(value, { exact: true })).first().check();
  await page.locator('button[type=submit], #submit').first().click();
  for (const end = Date.now() + 10_000; Date.now() < end; await sleep(200)) {
    const now = answers();
    if (now.length === before) continue;
    assert.equal(now.length, before + 1);
    assert.equal(now.at(-1).valid, true);
    assert.ok(JSON.stringify(now.at(-1).answer).includes(`"${value}"`), 'another answer was stored');
    return;
  }
  throw new Error(`no answer stored; the page says: ${(await page.locator('[role=status]').allInnerTexts()).join(' ')}`);
}

console.log(`from ${from.name}, ${serfa(from, '--version')}\nto   ${to.name}, ${serfa(to, '--version')}`);

console.log('\n# Before the update');
await start(from);
const page = join(from.skill, 'page.html');
const links = {
  form: linkIn(ask(from, 'form', '--page', page)),
  tab: linkIn(ask(from, 'tab', '--page', page)),
  decision: linkIn(serfa(from, 'ask', 'decision', '--schema', join(from.skill, 'briefing.json'), '--page', join(from.skill, 'briefing.html'))),
  inbox: serfa(from, 'dashboard'),
};
serfa(from, 'answer', 'form', '{"color":"red"}', '--comment', 'kept');
serfa(from, 'answer', 'form', '{"color":"green"}'); // stored as not valid
writeFileSync(file('note.html'), '<!doctype html><title>Note</title><p>standalone</p><img src="dot.svg">');
writeFileSync(file('dot.svg'), '<svg xmlns="http://www.w3.org/2000/svg" width="7" height="7"/>');
links.note = linkIn(serfa(from, 'publish', 'notes/a', file('note.html'), file('dot.svg')));
ask(from, 'closed');
const closed = run(from, 'close', 'closed', '--comment', 'no longer needed');
if (closed.code === 2) console.log('skip  closed and linked forms: the old version has no command for them');
else {
  assert.equal(closed.code, 0, closed.out);
  ask(from, 'replaced');
  ask(from, 'replacement', '--supersedes', 'replaced', '--follows', 'form');
}
const tab = await open(links.tab);
await tab.locator('button[type=submit]').waitFor();
const inbox = await open(links.inbox);
await inbox.getByText('Color').first().waitFor();
const before = snapshot(from);
const copy = file('copy.db');
serfa(from, 'dump', copy);
console.log(`made  ${same(before, before)}, a copy`);

console.log('\n# The new command, while the old server still runs');
await check('works, or asks for a restart', () => {
  const { code, out } = run(to, 'list');
  if (code === 0) return 'works';
  assert.match(out, /restart/);
  return out;
});

console.log('\n# After the update');
await stop();
await start(to);
await check('data and links kept', () => same(before, snapshot(to)));
await check('form left open in a tab: send', () => send(to, 'tab', tab, 'blue'));
await check('inbox left open in a tab: shows a new form', async () => {
  serfa(to, 'ask', 'after-the-update', '--schema', schema);
  await inbox.evaluate(() => document.dispatchEvent(new Event('visibilitychange', { bubbles: true })));
  await inbox.getByText('after-the-update').first().waitFor();
});
await check('old link of a form: send', async () => send(to, 'form', await open(links.form), 'blue'));
await check('old link of a decision: send', async () => send(to, 'decision', await open(links.decision), 'queue'));
await check('old link of the inbox', async () => (await open(links.inbox)).getByText('after-the-update').first().waitFor());
await check('old link of a standalone page', async () => {
  const note = await open(links.note);
  assert.equal(await note.locator('p').innerText(), 'standalone');
  assert.equal(await note.locator('img').evaluate(img => img.naturalWidth), 7, 'its image is missing');
});
await check('copy of the old version: restore', () => {
  serfa(to, 'restore', copy);
  return same(before, snapshot(to));
});

console.log('\n# Back to the old version');
await stop();
await start(from);
await check('on the new database: reads it, or says why not', () => {
  const { code } = run(from, 'list');
  if (code === 0) return same(before, snapshot(from));
  assert.match(log, /newer serfa/);
  return 'made by a newer serfa';
});
await stop();
for (const suffix of ['', '-wal', '-shm']) if (existsSync(db + suffix)) renameSync(db + suffix, `${db}${suffix}.new`);
await start(from);
await check('database moved aside, copy restored', () => {
  serfa(from, 'restore', copy);
  return same(before, snapshot(from));
});
await check('old link of a form: send', async () => send(from, 'form', await open(links.form), 'blue'));
await stop();

console.log('\n# With a public address');
// Kept by a command since 0.2.1, given to each start by an option in 0.2.0.
const keepAddress = version => runOffline(version, 'public-url', PUBLIC);
const kept = keepAddress(from);
if (kept.code) assert.match(kept.out, /unknown command/);
const published = await start(from, ...(kept.code ? ['--public-url', PUBLIC] : [])).then(() => true, error => {
  if (!error.message.includes('unknown option --public-url')) throw error;
  return false;
});
if (!published) console.log('skip  the old version has no public address');
else {
  const before = snapshot(from);
  assert.ok(before.forms.form.page_url.startsWith(`${PUBLIC}/`), before.forms.form.page_url);
  if (kept.code) {
    await check('the new command, while the old server still runs', () => {
      const { code, out } = run(to, 'list');
      assert.equal(code, 7, `exits with ${code}, and docs/releases/v0.2.1.md announces 7: ${out}`);
      assert.match(out, /restart/);
      return 'exits with 7 until the restart, as docs/releases/v0.2.1.md announces';
    }, 'known');
    await check('serfa public-url keeps the address', () => {
      const { code, out } = keepAddress(to);
      assert.equal(code, 0, out);
    });
  } else await check('the new command, while the old server still runs', () => same(before, snapshot(to)));
  await stop();
  await start(to);
  await check('restarted without --public-url: data and public links kept', () => same(before, snapshot(to)));
  await stop();
}

await browser.close();
console.log(failed ? `\n${failed} failed` : '\nall passed');
if (!failed) rmSync(dir, { recursive: true });
process.exitCode = failed ? 1 : 0;
