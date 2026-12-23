import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: a hundred status notices never evict the outstanding Undo`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 540 } });
  await page.evaluate(async () => {
    const { showToast } = await import('/src/bridge.ts');
    window.restores = 0;
    showToast('Removed', { ms: 30000, action: { label: 'Undo removal', run: () => window.restores++ } });
    for (let n = 1; n <= 100; n++) showToast(`Indexed file ${n}`, { ms: 30000 });
  });
  const stack = page.locator('.toasts');
  await stack.getByText('Indexed file 100', { exact: true }).waitFor();
  assert.deepEqual(await stack.locator('.message').allTextContents(), ['Removed', 'Indexed file 99', 'Indexed file 100']);
  const undo = stack.getByRole('button', { name: 'Undo removal' });
  await undo.press('Enter');
  await undo.waitFor({ state: 'hidden' });
  assert.equal(await page.evaluate(() => window.restores), 1);
});

test(`${browserName}: crowded Identities and Types keep the last row's menu reachable`, async t => {
  const page = await preview(t, { viewport: { width: 1200, height: 640 } });
  await page.evaluate(async () => {
    const { identities } = await import('/src/identities.ts');
    const { types } = await import('/src/savedTypes.ts');
    const common = { description: '', accent: '', updated: 1 };
    identities.list = Array.from({ length: 80 }, (_, i) => ({
      ...common, id: `i-${i}`, name: `Reviewer ${i}`, icon: '◈', project: '', changedByAgent: false,
      hasAgentsMd: false, fileCount: 0, linkCount: 0, docCount: 0,
    }));
    types.list = Array.from({ length: 80 }, (_, i) => ({
      ...common, id: `t-${i}`, name: `Reading list ${i}`, icon: '✦', count: i, sessions: [], hasApp: false, scope: 'project',
    }));
    identities.loaded = types.loaded = true;
  });
  const nextButton = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
  for (const label of ['Reviewer 79', 'Reading list 79']) {
    await page.getByRole('button', { name: label === 'Reviewer 79' ? 'Identities' : 'Types', exact: true }).press('Enter');
    const row = page.getByRole('button', { name: new RegExp(`^[◈✦] ${label}\\b`) });
    await row.focus();
    await page.keyboard.press(nextButton);
    if (label === 'Reviewer 79') {
      assert.equal(await page.evaluate(() => document.activeElement.getAttribute('aria-label')), 'Edit Identity');
      await page.keyboard.press(nextButton);
    }
    const more = page.getByRole('button', { name: `More actions for ${label}`, exact: true });
    await page.waitForFunction(el => {
      const { x, y, width, height } = el.getBoundingClientRect();
      return document.activeElement === el && el.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    }, await more.elementHandle());
    await page.keyboard.press('Enter');
    const menu = page.getByRole('menu');
    await menu.waitFor();
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'hidden' });
  }
  await page.locator('textarea[data-prompt]').click({ trial: true });
});
