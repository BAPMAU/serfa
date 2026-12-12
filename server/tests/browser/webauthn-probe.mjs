// Feasibility only: mocked loopback pages and a virtual authenticator.
// No server, account data, hardware authenticator or host authorization is used.
import { chromium } from 'playwright-core';

const browser = await chromium.launch({ channel: 'chrome' });
try {
  console.log(JSON.stringify({ browser: browser.version() }));
  for (const [host, verification] of [['localhost', true], ['127.0.0.1', true], ['localhost', false]]) {
    const page = await browser.newPage();
    try {
      await page.route('**/*', route => route.fulfill({
        contentType: 'text/html', body: '<!doctype html><title>WebAuthn probe</title><p>Virtual authenticator test</p>',
      }));
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('WebAuthn.enable');
      await cdp.send('WebAuthn.addVirtualAuthenticator', { options: {
        protocol: 'ctap2', transport: 'internal', hasResidentKey: true,
        hasUserVerification: verification, isUserVerified: verification, automaticPresenceSimulation: true,
      } });
      await page.goto(`http://${host}:17778`);
      const result = await page.evaluate(async host => {
        try {
          const credential = await navigator.credentials.create({ publicKey: {
            rp: { name: 'Serfa feasibility only', id: host },
            user: { id: new Uint8Array([1]), name: 'test', displayName: 'Test' },
            challenge: crypto.getRandomValues(new Uint8Array(32)),
            pubKeyCredParams: [{ type: 'public-key', alg: -7 }],
            authenticatorSelection: { authenticatorAttachment: 'platform', userVerification: 'required' },
            timeout: 5000,
          } });
          return { secureContext: isSecureContext, result: credential ? 'created' : 'null' };
        } catch (error) {
          return { secureContext: isSecureContext, result: error.name, message: error.message };
        }
      }, host);
      console.log(JSON.stringify({ host, verification, ...result }));
    } finally { await page.close(); }
  }
} finally { await browser.close(); }
