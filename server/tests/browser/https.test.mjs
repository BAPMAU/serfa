// serfa behind an HTTPS proxy of its machine (`serve --public-url`, contracts v8 and v9), in a real
// browser: the `Secure` cookie, and what a page of another port of the same host can do with it.
// server/tests/public.rs sends the same requests without a browser.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import http from 'node:http';
import https from 'node:https';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { chromium } from 'playwright-core';
import { pale } from './contrast.mjs';

const run = promisify(execFile);
const root = fileURLToPath(new URL('../../../', import.meta.url));
const host = 'box.example.ts.net'; // Chrome alone knows it, and takes it to loopback.
const seen = []; // The requests that went through the proxy.
let browser, dir, serfa, serfaPort, origin, elsewhere, cli;
const servers = [];

async function listen(server) {
  servers.push(server);
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  return server.address().port;
}

// The binary of this tree: `cargo test`, which runs next in CI, finds it built.
async function build() {
  const { stdout } = await run('cargo', ['build', '--locked', '--bin', 'serfa', '--message-format=json'],
    { cwd: root, maxBuffer: 64 << 20 });
  return stdout.split('\n').filter(Boolean).map(l => JSON.parse(l)).findLast(m => m.executable).executable;
}

// Ends TLS, and passes `Host` and `Origin` on as they come.
function proxy(req, res) {
  const { method, url, headers } = req;
  const up = http.request({ host: '127.0.0.1', port: serfaPort, method, path: url, headers }, back => {
    seen.push({ method, url, origin: headers.origin, cookie: headers.cookie, status: back.statusCode });
    res.writeHead(back.statusCode, back.headers);
    back.pipe(res);
  });
  up.on('error', () => res.destroy());
  res.on('close', () => up.destroy());
  req.pipe(up);
}

before(async () => {
  dir = await mkdtemp(join(tmpdir(), 'serfa-https-'));
  const [key, cert] = [join(dir, 'key.pem'), join(dir, 'cert.pem')];
  await run('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1', '-subj', `/CN=${host}`,
    '-addext', `subjectAltName=DNS:${host}`, '-keyout', key, '-out', cert]);
  const tls = { key: await readFile(key), cert: await readFile(cert) };
  origin = `https://${host}:${await listen(https.createServer(tls, proxy))}`;
  const other = https.createServer(tls, (_, res) => res.end('<!doctype html><title>Another program</title>'));
  elsewhere = `https://${host}:${await listen(other)}/`;

  // Always an explicit address and database: never the serfa installed on this machine.
  const free = http.createServer();
  serfaPort = await listen(free);
  await new Promise(resolve => free.close(resolve));
  const own = ['--addr', `127.0.0.1:${serfaPort}`, '--data', join(dir, 'serfa.db')];
  const env = { ...process.env, HOME: dir };
  const binary = await build();
  cli = async (...args) => (await run(binary, [...args, ...own], { env, timeout: 10_000 })).stdout;
  serfa = spawn(binary, ['serve', ...own, '--public-url', origin], { env, stdio: 'ignore' });
  for (let tries = 0; ; tries++) {
    try { await cli('list'); break; } catch (error) {
      assert.ok(serfa.exitCode === null && tries < 100, `serfa does not serve: ${error.message}`);
      await new Promise(resolve => setTimeout(resolve, 100));
    }
  }
  browser = await chromium.launch({ channel: 'chrome', args: [`--host-resolver-rules=MAP ${host} 127.0.0.1`] });
});

after(async () => {
  await browser?.close();
  serfa?.kill();
  for (const server of servers) { server.close(); server.closeAllConnections(); }
  if (dir) await rm(dir, { recursive: true, force: true });
});

test('a person answers, archives and reads at the public address, and another port writes nothing', async t => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  t.after(() => context.close());
  context.setDefaultTimeout(5000);
  const page = await context.newPage();
  const link = async (...args) => {
    const [found] = (await cli(...args)).match(/https:\/\/\S+/) ?? [];
    assert.ok(found?.startsWith(origin + '/'), `${args[0]} prints a link to ${origin}`);
    return found;
  };
  const answers = async () => JSON.parse(await cli('show', 'q', '--json')).answers;
  const formCookie = async () => (await context.cookies()).find(c => c.name === 'serfa_key');

  // 1. The link sets the key as a cookie that never leaves HTTPS, and leaves the address bar.
  const schema = join(dir, 'schema.json');
  await writeFile(schema, JSON.stringify({ title: 'From the phone', type: 'object', properties: {} }));
  const form = await link('ask', 'q', '--schema', schema, '--page', join(root, 'skills/serfa/page.html'));
  await page.goto(form);
  await page.waitForURL(`${origin}/forms/q/page`);
  const { secure, httpOnly, sameSite, path } = await formCookie();
  assert.deepEqual({ secure, httpOnly, sameSite, path },
    { secure: true, httpOnly: true, sameSite: 'Strict', path: '/forms/q' });

  // 2. The page answers with it.
  await page.locator('textarea.comment').fill('from the phone');
  await page.getByRole('button', { name: 'Send' }).click();
  await page.getByText('Answer saved.').waitFor();
  assert.deepEqual((await answers()).map(a => [a.comment, a.provenance]), [['from the phone', 'form_key']]);

  // 3. A page of another port: the browser sends it the cookie of the form, serfa refuses its write.
  const stranger = await context.newPage();
  await stranger.goto(elsewhere);
  await stranger.evaluate(url => fetch(url, { method: 'POST', mode: 'no-cors', credentials: 'include',
    body: '{"comment":"from elsewhere"}' }), `${origin}/forms/q/answers`);
  const write = seen.findLast(r => r.method === 'POST');
  assert.equal(write.origin + '/', elsewhere);
  assert.match(write.cookie, /serfa_key=/, 'the cookie goes to every port: only the guard stops this write');
  assert.equal(write.status, 403);
  assert.equal((await answers()).length, 1);

  // 4. The inbox lists the answered form, and archives it.
  await page.goto(await link('dashboard'));
  await page.getByRole('button', { name: /^Answered/ }).click();
  const row = page.locator('li.q', { hasText: 'From the phone' });
  await row.getByRole('checkbox').check();
  await page.locator('#close').click();
  await page.getByRole('button', { name: /^Archived\s*1$/ }).waitFor();

  // 5. The link of the archived form says so, and still opens the page.
  await context.clearCookies();
  await page.goto(form);
  await page.getByText('Archived', { exact: true }).waitFor();
  assert.equal((await formCookie()).secure, true);
  await page.getByRole('link', { name: 'Answer anyway' }).click();
  await page.locator('textarea.comment').waitFor();

  // 6. A standalone page opens too.
  const report = join(dir, 'report.html');
  await writeFile(report, '<!doctype html><title>Report</title><p>All is well</p>');
  await page.goto(await link('publish', 'report', report));
  await page.getByText('All is well').waitFor();

  // Nothing else was turned away on the way.
  assert.deepEqual(seen.filter(r => r.status >= 400), [write]);
});

// Contract v9: the policy of every response, as a browser applies it.
test('only a page of serfa shows serfa in a frame', async t => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  t.after(() => context.close());
  context.setDefaultTimeout(5000);
  const page = await context.newPage();
  // The address the frame ends at, once it has loaded: Chrome puts its own error page in a refused one.
  const framed = async url => {
    await page.evaluate(src => new Promise(resolve => {
      const frame = document.createElement('iframe');
      frame.onload = resolve;
      frame.src = src;
      document.body.replaceChildren(frame);
    }), url);
    return page.frames().at(-1).url();
  };
  await page.goto(origin);
  assert.equal(await framed(`${origin}/`), `${origin}/`);
  await page.goto(elsewhere);
  assert.equal(await framed(`${origin}/`), 'chrome-error://chromewebdata/');
});

// Why a standalone page keeps its own policy: its origin is opaque, so `'self'` would refuse its own files.
test('a standalone page shows its own files in a frame', async t => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  t.after(() => context.close());
  context.setDefaultTimeout(5000);
  const page = await context.newPage();
  await writeFile(join(dir, 'part.html'), '<!doctype html><title>Part</title><p>The part</p>');
  await writeFile(join(dir, 'whole.html'), '<!doctype html><title>Whole</title><p>The whole</p><iframe src="part.html"></iframe>');
  const [link] = (await cli('publish', 'whole', join(dir, 'whole.html'), join(dir, 'part.html'))).match(/https:\/\/\S+/);
  await page.goto(link);
  await page.frameLocator('iframe').getByText('The part').waitFor();
});

test('every text of the page of an archived form is readable, light and dark', async t => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  t.after(() => context.close());
  context.setDefaultTimeout(5000);
  const page = await context.newPage();
  const schema = join(dir, 'logo.json');
  await writeFile(schema, JSON.stringify({ title: 'Quel logo ?', type: 'object', properties: {} }));
  const [link] = (await cli('ask', 'logo', '--schema', schema, '--page', join(root, 'skills/serfa/page.html'))).match(/https:\/\/\S+/);
  await cli('ask', 'logo-v2', '--schema', schema, '--page', join(root, 'skills/serfa/page.html'));
  await cli('close', 'logo', '--superseded-by', 'logo-v2', '--comment', 'plus utile');
  await page.goto(link);
  await page.getByRole('link', { name: 'Open logo-v2' }).waitFor();
  for (const colorScheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme });
    assert.deepEqual(await pale(page), [], colorScheme);
  }
});
