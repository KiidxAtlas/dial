import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

for (const outcome of ['abort', 'confirm']) {
  test(`${browserName}: after ${outcome}, stale clicks cannot accept a replacement and Cancel regains focus`, async t => {
    const page = await preview(t, { viewport: { width: 360, height: 460 } });
    const input = page.locator('textarea[data-prompt]');
    await input.focus();
    await page.evaluate(async () => {
      const { ask } = await import('/src/confirmation.ts');
      window.pending = new AbortController();
      window.first = ask('Stop the running process?', { title: 'Close shell?', okLabel: 'Close' }, window.pending.signal);
    });
    const dialog = page.locator('dialog[open]');
    await dialog.getByRole('button', { name: 'Close' }).focus();
    await page.evaluate(async outcome => {
      const { ask } = await import('/src/confirmation.ts');
      window.oldAction = document.activeElement;
      window.overlap = ask('Different action', { title: 'Another question?' });
      if (outcome === 'abort') window.pending.abort();
      else window.oldAction.click();
      window.second = ask('This chat will be permanently deleted. This cannot be undone.', {
        title: 'Delete chat?', kind: 'warning', okLabel: 'Delete permanently',
      });
      // The old control is still visible until Vue updates the dialog.
      window.oldAction.click();
    }, outcome);
    await page.getByRole('dialog', { name: 'Delete chat?' }).waitFor();
    await page.evaluate(() => window.oldAction.click());
    assert.deepEqual(await page.evaluate(() => Promise.all([window.first, window.overlap])), [outcome === 'confirm', false]);
    assert.deepEqual(await dialog.locator('button:focus').allTextContents(), ['Cancel']);
    await page.keyboard.press('Enter');
    assert.equal(await page.evaluate(() => window.second), false);
    assert.equal(await input.evaluate(el => document.activeElement === el), true);
  });
}
