import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: Settings hubs open an available child from welcome, including keyboard search`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
    ui.settingsTab = 'model-settings';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  const heading = name => settings.getByRole('heading', { name, exact: true });
  await heading('Image generation').waitFor();
  await settings.getByText('Open a project to change these settings.', { exact: true }).waitFor();
  const search = settings.getByRole('textbox', { name: 'Search settings' });
  for (const [query, destination] of [['Features', 'Companion'], ['Model settings', 'Image generation']]) {
    await search.fill(query);
    await settings.getByRole('button', { name: new RegExp(`^${query} `) }).press('Enter');
    await heading(destination).waitFor();
    assert.equal(await search.inputValue(), '');
    assert.equal(await settings.locator('button:focus[aria-current="page"]').count(), 1);
  }
  await settings.getByRole('button', { name: 'Appearance', exact: true }).press('Enter');
  await heading('Appearance').waitFor();
  const overflow = await settings.locator('.body').evaluate(el => el.scrollWidth - el.clientWidth);
  assert.ok(overflow <= 1, `Appearance overflows by ${overflow}px`);
});

test(`${browserName}: wide usage tables scroll without moving Settings`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'usage';
    ui.settingsOpen = true;
  });
  const tools = page.getByRole('region', { name: 'Tool usage' });
  await tools.waitFor();
  assert.equal(await tools.getAttribute('tabindex'), '0');
  await tools.press('ArrowRight');
  await page.waitForFunction(() => document.querySelector('[aria-label="Tool usage"]').scrollLeft > 0);
  assert.ok(await page.locator('.settings .body').evaluate(el => el.scrollWidth <= el.clientWidth + 1));
});
