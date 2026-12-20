import assert from 'node:assert/strict';
import { after, before } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

export const browserName = process.env.DIAL_UI_BROWSER ?? 'chromium';
const engine = { chromium, webkit }[browserName];
assert.ok(engine?.launch, `Unknown UI test browser: ${browserName}`);
let browser, server;

before(async () => {
  server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  await server.listen();
  browser = await engine.launch();
});
after(async () => {
  try { await browser?.close(); } finally { await server?.close(); }
});

/** Separate context per scenario so persisted drafts, guide ticks and layout never leak across tests. */
export async function preview(t, { state = 'idle', ready = '.k-assistant .prose', ...options } = {}) {
  const page = await browser.newPage({ reducedMotion: 'reduce', ...options });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  page.setDefaultTimeout(10000);
  const url = `http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=${state}`;
  assert.ok((await page.goto(url)).ok());
  await page.locator(ready).first().waitFor();
  return page;
}
