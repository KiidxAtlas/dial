import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: native menu items run the page's commands, and wait behind a dialog`, async t => {
  const page = await preview(t, { state: 'session', ready: '.sidebar' });
  page.setDefaultTimeout(6000);
  const menu = id => page.evaluate(async id => (await import('/src/commands.ts')).runMenuCommand(id), id);
  const state = key => page.evaluate(async key => (await import('/src/ui.ts')).ui[key], key);

  await menu('palette');
  assert.equal(await state('paletteOpen'), true);
  await menu('settings');
  assert.equal(await state('settingsOpen'), false, 'an open palette keeps the window');
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.paletteOpen = false; });
  await page.locator('[aria-modal="true"]').waitFor({ state: 'detached' });

  await page.locator('.sidebar').waitFor();
  await menu('sidebar');
  await page.locator('.sidebar').waitFor({ state: 'hidden' });
  await menu('sidebar');
  await page.locator('.sidebar').waitFor();

  await menu('settings');
  await page.getByRole('dialog', { name: 'Settings' }).waitFor();
});

test(`${browserName}: a menu item that needs a project says so without one`, async t => {
  const page = await preview(t, { state: 'session', ready: '.sidebar' });
  page.setDefaultTimeout(6000);
  await page.evaluate(async () => {
    const { snapshot } = await import('/src/bridge.ts');
    snapshot.value = { ...snapshot.value, workspace: null };
    (await import('/src/commands.ts')).runMenuCommand('new');
  });
  await page.getByText('Open a project first.').waitFor();
});
