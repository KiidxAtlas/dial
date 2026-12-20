import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';
import { AUTO_RECONNECT_SECONDS } from '../src/autoReconnect.ts';

const patch = (page, fields) => page.evaluate(fields => window.__preview.patch(fields), fields);
const failed = problem => ({ state: 'failed', problem, error: `Diagnostic: ${problem}` });
const ended = { state: 'ended' };
const elapsed = AUTO_RECONNECT_SECONDS * 1000 + 100;

async function outage(t) {
  const page = await preview(t);
  await page.clock.install();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.retries = [];
    ipc.invoke = (cmd, args) => cmd === 'reconnect'
      ? new Promise((resolve, reject) => window.retries.push({ resolve, reject }))
      : invoke(cmd, args);
  });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Keep this draft');
  const { sessionId, connection } = await page.evaluate(() => window.__preview.snap);
  const partial = { kind: 'assistant', text: 'Partial response', reasoning: '' };
  const user = { kind: 'user', text: 'Explain', images: 0 };
  await patch(page, { turnRunning: true, entries: [user, { ...partial, streaming: true }] });
  const stop = page.locator('.send-group').getByRole('button', { name: /Stop/ });
  await stop.waitFor();
  await patch(page, { connection: ended, turnRunning: false, entries: [user, { ...partial, streaming: false, abandoned: true }] });
  await stop.waitFor({ state: 'hidden' });
  assert.equal(await page.getByRole('button', { name: 'Regenerate answer' }).count(), 0);
  const banner = page.locator('.disconnect');
  await banner.getByRole('status').waitFor();
  return { page, banner, prompt, sessionId, connection };
}

test(`${browserName}: countdown stops when the outage no longer applies`, async t => {
  for (const change of [{ sessionId: 'different' }, { engineId: 12345 }, { connection: failed('missing') }]) {
    const { page, banner } = await outage(t);
    await patch(page, change);
    assert.equal(await banner.getByRole('status').count(), 0, JSON.stringify(change));
    await page.clock.runFor(elapsed);
    assert.equal(await page.evaluate(() => window.retries.length), 0);
  }
});

test(`${browserName}: a late refusal belongs only to the original outage`, async t => {
  const { page, banner } = await outage(t);
  await page.clock.runFor(elapsed);
  await patch(page, { sessionId: 'different', connection: failed('other') });
  await page.evaluate(() => window.retries[0].reject('Protected A'));
  assert.doesNotMatch(await banner.innerText(), /Protected A/);
});

test(`${browserName}: failed retry then late success leaves the new chat alone and never resends the draft`, async t => {
  const { page, banner, prompt, sessionId, connection } = await outage(t);
  await page.clock.runFor(elapsed);
  await page.evaluate(() => window.retries[0].reject('Protected work'));
  await banner.getByText(/Protected work/).waitFor();
  assert.equal(await prompt.inputValue(), 'Keep this draft');
  await banner.getByRole('button', { name: 'Reconnect' }).press('Enter');
  await patch(page, { sessionId: 'different', connection });
  await banner.waitFor({ state: 'hidden' });
  assert.equal(await prompt.inputValue(), '');
  await prompt.fill('Another draft');
  await page.evaluate(() => window.retries[1].resolve());
  assert.equal(await prompt.inputValue(), 'Another draft');
  await patch(page, { sessionId });
  assert.equal(await prompt.inputValue(), 'Keep this draft');
  assert.ok(!await page.evaluate(() => window.__preview.calls.includes('send_prompt')));
});

test(`${browserName}: offline recovery offers only relevant actions and keeps the prompt in view`, async t => {
  const page = await preview(t, { state: 'offline', ready: '.composer.offline', viewport: { width: 360, height: 540 } });
  const banner = page.locator('.disconnect');
  for (const [problem, action] of [['other', null], ['missing', 'Install Dial engine'], ['unlaunchable', 'Install Dial engine'], ['incompatible', 'Update Dial engine']]) {
    await patch(page, { connection: failed(problem) });
    assert.deepEqual(await banner.getByRole('button').allTextContents().then(texts => texts.map(text => text.trim())),
      [action, 'Copy error', 'Reconnect'].filter(Boolean), problem);
    await banner.getByRole('button', { name: 'Reconnect' }).click({ trial: true });
    const box = await page.locator('textarea[data-prompt]').boundingBox();
    assert.ok(box && box.y + box.height <= 540 && box.y > 0, problem);
  }
});
