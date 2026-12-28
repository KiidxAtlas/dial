import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

test(`${name}: /loop shows its limit by the composer and stops by keyboard at a narrow width`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 600 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.sends = [];
    window.turns = [];
    ipc.invoke = (cmd, args) => {
      if (cmd === 'send_prompt') window.sends.push(args.text);
      if (cmd === 'engine_call' && args.method === 'evidence') {
        return Promise.resolve({ session_id: window.__preview.snap.sessionId, turns: [...window.turns] });
      }
      return invoke(cmd, args);
    };
  });
  const finish = () => page.evaluate(() => {
    window.turns.unshift({ id: `t${window.turns.length}`, outcome: 'completed' });
    window.__preview.patch({ turnRunning: false });
  });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('/loop 3 check the build');
  await prompt.press('Enter');
  const loop = page.getByRole('region', { name: 'Loop' });
  await loop.getByText('2 of 3 iterations remaining').waitFor();
  assert.equal(await prompt.inputValue(), '');
  await loop.getByText('Loop running').waitFor();

  await finish();
  await loop.getByText('1 of 3 iterations remaining').waitFor();
  await prompt.fill('my own words');
  await finish();
  await loop.getByText('Next run waits until you send or clear your draft').waitFor();
  assert.deepEqual(await page.evaluate(() => window.sends), ['check the build', 'check the build']);

  const stop = loop.getByRole('button', { name: 'Stop loop' });
  for (const box of [await loop.boundingBox(), await stop.boundingBox()]) {
    assert.ok(box.x >= 0 && box.x + box.width <= 360, 'the loop fits the narrow window');
  }
  await prompt.focus();
  for (let i = 0; i < 40 && !await stop.evaluate(el => el === document.activeElement); i++) await page.keyboard.press('Shift+Tab');
  assert.equal(await stop.evaluate(el => el === document.activeElement), true, 'Stop is in the tab order');
  await page.keyboard.press('Enter');
  await loop.waitFor({ state: 'hidden' });
  await page.waitForFunction(() => document.activeElement?.matches('textarea[data-prompt]'));
  assert.equal(await prompt.inputValue(), 'my own words');
  await prompt.fill('');
  await page.waitForTimeout(1500);
  assert.equal((await page.evaluate(() => window.sends)).length, 2);
});
