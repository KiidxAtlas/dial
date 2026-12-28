import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const out = '.tmp/browser-extension-settings';
mkdirSync(out, { recursive: true });

async function open(t, options) {
  const page = await preview(t, options);
  page.setDefaultTimeout(6000);
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'integrations';
    ui.settingsOpen = true;
  });
  const group = page.locator('section.settings .s-group', { has: page.getByRole('heading', { name: 'Chrome extension', exact: true }) });
  await group.waitFor();
  return { page, group, toggle: group.getByRole('switch', { name: 'Use my Chrome tabs' }) };
}
const saved = (page, key) => page.evaluate(async key => {
  const { engineCall } = await import('/src/engineTools.ts');
  return (await engineCall('get_settings', { key })).value;
}, key);

test(`${browserName}: the Chrome extension is set up, switched on and checked in Settings`, async t => {
  const { page, group, toggle } = await open(t);
  await page.waitForFunction(() => !document.querySelector('[role="switch"][aria-label="Use my Chrome tabs"]').disabled);
  assert.equal(await toggle.getAttribute('aria-checked'), 'false');

  await group.getByRole('button', { name: 'Set up extension' }).click();
  await group.getByText('/Users/demo/.dial/browser-extension', { exact: true }).waitFor();
  await group.getByText('Developer mode').waitFor();

  // Cancelling grants nothing.
  await toggle.click();
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  assert.equal(await toggle.getAttribute('aria-checked'), 'false');
  assert.equal(await saved(page, 'browser.allow_attach'), false);

  await toggle.click();
  await page.getByRole('button', { name: 'Turn on', exact: true }).click();
  await group.getByText('Not connected', { exact: true }).waitFor();
  assert.equal(await toggle.getAttribute('aria-checked'), 'true');
  assert.deepEqual([await saved(page, 'browser.allow_attach'), await saved(page, 'browser.relay')], [true, true]);
  await group.scrollIntoViewIfNeeded();
  await page.screenshot({ path: `${out}/waiting.png` });

  await page.evaluate(() => { window.__chromeExtension = { connected: true, message: 'connected' }; });
  await group.getByRole('button', { name: 'Check again' }).click();
  await group.getByText('Connected', { exact: true }).waitFor();

  // Turning it off needs no confirmation.
  await toggle.click();
  await page.waitForFunction(() => document.querySelector('[role="switch"][aria-label="Use my Chrome tabs"]').getAttribute('aria-checked') === 'false');
  assert.equal(await saved(page, 'browser.relay'), false);
});

test(`${browserName}: the Chrome extension steps fit a narrow window`, async t => {
  const { page, group } = await open(t, { viewport: { width: 400, height: 760 }, colorScheme: 'light' });
  await group.getByRole('button', { name: 'Set up extension' }).click();
  await group.getByText('Developer mode').waitFor();
  await group.scrollIntoViewIfNeeded();
  await page.screenshot({ path: `${out}/narrow.png` });
  assert.ok(await page.locator('.settings .body').evaluate(el => el.scrollWidth <= el.clientWidth + 1));
});
