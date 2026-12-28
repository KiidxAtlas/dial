// The pages Dial ships outside Desktop: the shared-session page, the live collaboration viewer and
// the Chrome extension popup. Each runs as shipped, with real encryption, in a real browser.
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { gzipSync } from 'node:zlib';
import { webcrypto as crypto } from 'node:crypto';
import { chromium, webkit } from 'playwright';

const name = process.env.DIAL_UI_BROWSER ?? 'chromium';
const repo = new URL('../../../', import.meta.url);
const file = path => readFileSync(new URL(path, repo), 'utf8');
const out = '.tmp/shipped-pages';
let browser;
before(async () => { mkdirSync(out, { recursive: true }); browser = await { chromium, webkit }[name].launch(); });
after(() => browser?.close());

const hostile = '<img src=x onerror="window.pwned=1"><script>window.pwned=1</script>';
const records = [
  { type: 'session', id: 's1', cwd: '/work/app', model: 'example' },
  { type: 'session_title', title: 'Fix the login redirect' },
  { type: 'message', message: { role: 'user', content: `Why does login loop? ${hostile}` } },
  { type: 'message', message: { role: 'session_state', patch: { reliability: { mutations: 1 } } } },
  { type: 'message', message: { role: 'assistant', content: 'Checking `auth.ts` first.', tool_calls: [{ id: 'c1', function: { name: 'read', arguments: '{"path":"src/auth.ts"}' } }] } },
  { type: 'message', message: { role: 'tool', tool_call_id: 'c1', content: 'export const next = "/login";' } },
  { type: 'message', message: { role: 'user', content: [{ type: 'image_url', image_url: { url: 'data:,' } }, { type: 'text', text: 'Here is a screenshot.' }] } },
  { type: 'compaction', summary: 'Login loops because `next` points back at itself.' },
  { type: 'message', message: { role: 'assistant', content: 'The redirect target is the login page:\n\n```ts\nexport const next = "/home";\n```\n\nThat stops the loop.' } },
];

async function open(t, scheme = 'dark', viewport = { width: 900, height: 760 }) {
  const context = await browser.newContext({ colorScheme: scheme, viewport });
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => { await context.close(); assert.deepEqual(errors, []); });
  return page;
}

async function readsAsChat(page) {
  await page.getByText('That stops the loop.', { exact: true }).waitFor();
  assert.equal(await page.locator('article.user:visible').count(), 2);
  assert.match(await page.locator('article.user').first().innerText(), /<img src=x/, 'markup in a message stays text');
  assert.equal(await page.evaluate(() => window.pwned), undefined);
  await page.getByText('[Image]').waitFor();
  assert.equal(await page.locator('article.assistant pre', { hasText: '"/home"' }).innerText(), 'export const next = "/home";');
  // Tool work is folded, and named by the call that made it.
  const result = page.getByText('Result from read', { exact: true });
  assert.equal(await page.getByText('export const next = "/login";').isVisible(), false);
  await result.press('Enter');
  await page.getByText('export const next = "/login";').waitFor();
  // Bookkeeping stays reachable without being in the way.
  const record = page.getByText('Record: message', { exact: true });
  assert.equal(await record.isVisible(), false);
  await page.getByLabel('Show raw records').check();
  await record.waitFor();
  await page.getByLabel('Show raw records').uncheck();
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
}

async function serveShare(page, value) {
  const key = crypto.getRandomValues(new Uint8Array(32)), iv = crypto.getRandomValues(new Uint8Array(12));
  const magic = new TextEncoder().encode('DIALSHR1');
  const secret = await crypto.subtle.importKey('raw', key, { name: 'AES-GCM' }, false, ['encrypt']);
  const sealed = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: magic }, secret, gzipSync(JSON.stringify(value)));
  const bytes = Buffer.concat([magic, iv, new Uint8Array(sealed)]);
  await page.route('http://localhost/**', route => route.request().isNavigationRequest()
    ? route.fulfill({ contentType: 'text/html', body: file('packages/viewers/src/share-viewer/index.html') })
    : route.fulfill({ contentType: 'application/octet-stream', body: bytes }));
  return `http://localhost/s/1#${Buffer.from(key).toString('base64url')}`;
}

for (const scheme of ['dark', 'light']) {
  test(`${name}: a shared session reads as a conversation (${scheme})`, async t => {
    const page = await open(t, scheme, scheme === 'light' ? { width: 390, height: 760 } : undefined);
    await page.goto(await serveShare(page, records));
    await page.getByRole('heading', { name: 'Fix the login redirect' }).waitFor();
    await page.getByRole('status').getByText(/Read-only · decrypted in this browser.*3 raw records hidden/).waitFor();
    await page.screenshot({ path: `${out}/share-${scheme}.png` });
    await readsAsChat(page);
  });
}

test(`${name}: an empty share and a missing key say so`, async t => {
  const page = await open(t);
  const url = await serveShare(page, []);
  await page.goto(url);
  await page.getByText('This share has no messages to show.').waitFor();
  await page.goto('about:blank');
  await page.goto(url.split('#')[0]);
  await page.locator('[role="status"].error').getByText('Missing decryption key fragment.').waitFor();
});

test(`${name}: the live viewer renders the same conversation and keeps the reader's place`, async t => {
  const page = await open(t);
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const key = await crypto.subtle.importKey('raw', secret, { name: 'AES-GCM' }, false, ['encrypt']);
  const signer = await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify']);
  const link = Buffer.concat([Buffer.from([4]), secret, new Uint8Array(await crypto.subtle.exportKey('raw', signer.publicKey))]).toString('base64url');
  let socket, sequence = 0;
  const connected = new Promise(resolve => { page.routeWebSocket(/relay\.test/, ws => { socket = ws; resolve(); }); });
  const send = async frame => {
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const body = Buffer.from(JSON.stringify({ ...frame, role: 'host', epoch: 'e', transportSeq: ++sequence }));
    const sealed = new Uint8Array(await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, key, body));
    const signed = Buffer.concat([iv, sealed]);
    socket.send(Buffer.concat([Buffer.alloc(4), signed, new Uint8Array(await crypto.subtle.sign('Ed25519', signer.privateKey, signed))]));
  };
  await page.route('http://localhost/**', route => route.fulfill({ contentType: 'text/html', body: file('packages/viewers/src/collab-web/index.html') }));
  await page.goto(`http://localhost/#ws://relay.test/r/room.${link}`);
  await connected;
  await send({ t: 'welcome' });
  await send({ t: 'snapshot-chunk', entries: records, final: true });
  await readsAsChat(page);
  await page.screenshot({ path: `${out}/live-dark.png` });
  let seq = records.length;
  const say = text => send({ t: 'entry', seq: seq++, entry: { role: 'assistant', content: text } });
  await say('Long answer.\n'.repeat(80));
  await say('Newest at the end');
  await page.getByText('Newest at the end').waitFor();
  assert.ok(await page.evaluate(() => scrollY + innerHeight >= document.body.scrollHeight - 2), 'follows at the end');
  await page.evaluate(() => scrollTo(0, 0));
  await say('Arrived while reading');
  await page.getByText('Arrived while reading').waitFor();
  assert.equal(await page.evaluate(() => scrollY), 0);
});

test(`${name}: the extension popup explains each state and recovers by itself`, async t => {
  for (const scheme of ['dark', 'light']) {
    const page = await open(t, scheme, { width: 320, height: 260 });
    await page.addInitScript(() => {
      window.relay = { connected: false, port: 9224, lastError: 'the relay on 127.0.0.1:9224 is not reachable' };
      window.sent = [];
      window.chrome = { runtime: { sendMessage: (message, reply) => { window.sent.push(message.t); setTimeout(() => reply(window.relay)); } } };
    });
    await page.route('http://localhost/**', route => {
      const js = new URL(route.request().url()).pathname === '/popup.js';
      return route.fulfill({ contentType: js ? 'text/javascript' : 'text/html', body: file(`runtimes/browser-extension/popup.${js ? 'js' : 'html'}`) });
    });
    await page.goto('http://localhost/popup.html');
    await page.getByRole('status').getByText('Not connected').waitFor();
    await page.getByText('The relay on 127.0.0.1:9224 is not reachable.', { exact: true }).waitFor();
    await page.getByText('dial browser-relay status').waitFor();
    await page.screenshot({ path: `${out}/popup-${scheme}.png` });
    await page.getByRole('button', { name: 'Reconnect' }).click();
    await page.getByRole('button', { name: 'Reconnecting…' }).waitFor();
    assert.ok(await page.evaluate(() => window.sent.includes('reconnect')));
    await page.evaluate(() => { window.relay = { connected: true, port: 9224 }; });
    await page.getByRole('status').getByText('Connected to Dial').waitFor();
    assert.equal(await page.getByRole('button').count(), 0);
    await page.evaluate(() => { window.relay = undefined; });
    await page.getByRole('status').getByText('Extension not responding').waitFor();
  }
});
