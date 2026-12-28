import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const privacy = page => page.getByRole('button', { name: 'Capture privacy' });
/** With nothing capturing, privacy opens from the composer's + menu. */
async function openPrivacy(page) {
  await page.getByRole('button', { name: 'Add files and more' }).press('Enter');
  await page.getByRole('menuitem', { name: 'Capture privacy…' }).press('Enter');
}
const panel = page => page.getByRole('region', { name: 'Capture privacy' });
/** Wait for one row of the panel to show a value. */
const row = (page, term, value) => panel(page)
  .locator(`dt:text-is("${term}") + dd:text-is("${value}")`).waitFor();

test(`${browserName}: narrow privacy controls stay reachable while voice changes chats`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 540 } });
  const trigger = privacy(page);
  await page.evaluate(() => {
    const { snap, patch } = window.__preview;
    patch({ voice: { ...snap.voice, listening: true, wakeWord: 'Dial', wakeActive: true } });
  });
  await trigger.press('Enter');
  await row(page, 'Wake word', 'Heard · local');
  const pause = panel(page).getByRole('button', { name: 'Pause all capture' });
  await page.screenshot({ path: `.tmp/ui-audit/${browserName}/privacy.png`, animations: 'disabled' });
  for (const target of [trigger, panel(page), pause]) {
    const box = await target.boundingBox();
    assert.ok(box && box.x >= 0 && box.y >= 0 && box.x + box.width <= 360 && box.y + box.height <= 540, `${target}: ${JSON.stringify(box)}`);
  }
  await pause.click({ trial: true });
  const initial = await page.evaluate(() => {
    const { snap: { sessionId, voice }, patch } = window.__preview;
    patch({ sessionId: 'another-chat', voice: { ...voice, listening: false, wakeActive: false } });
    return { sessionId, voice };
  });
  await row(page, 'Voice microphone', 'Not listening');
  await row(page, 'Wake word', 'Not listening');
  await page.evaluate(state => window.__preview.patch(state), initial);
  await row(page, 'Wake word', 'Heard · local');
  await pause.press('Escape');
  await panel(page).waitFor({ state: 'detached' });
  assert.ok(await trigger.evaluate(el => el === document.activeElement));
  await page.evaluate(() => {
    const { snap, patch } = window.__preview;
    patch({ voice: { ...snap.voice, listening: false, wakeActive: false } });
  });
  await trigger.waitFor({ state: 'hidden' });
  await openPrivacy(page);
  await row(page, 'Voice microphone', 'Not listening');
  await row(page, 'Wake word', 'Not listening');
});

test(`${browserName}: a delayed initial status cannot undo a confirmed pause`, async t => {
  const page = await preview(t);
  await page.evaluate(() => {
    const bridge = window.__dialDevInternals;
    const invoke = bridge.invoke.bind(bridge);
    bridge.invoke = async (cmd, args) => {
      const result = await invoke(cmd, args);
      if (cmd === 'capture_paused') await new Promise(resolve => { window.releaseStatus = resolve; });
      return result;
    };
  });
  assert.equal(await privacy(page).count(), 0, 'nothing is capturing');
  await openPrivacy(page);
  await page.waitForFunction(() => !!window.releaseStatus);
  await panel(page).getByRole('button', { name: 'Pause all capture' }).click();
  const resume = panel(page).getByRole('button', { name: 'Resume capture' });
  await resume.waitFor();
  await panel(page).getByText('Paused', { exact: true }).first().waitFor();
  await page.evaluate(async () => {
    window.releaseStatus();
    await new Promise(resolve => requestAnimationFrame(resolve));
  });
  assert.ok(await resume.isVisible());
});

test(`${browserName}: a late resume acknowledgement cannot undo a newer pause event`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 480 } });
  assert.equal(await privacy(page).count(), 0, 'nothing is capturing');
  await openPrivacy(page);
  await panel(page).getByRole('button', { name: 'Pause all capture' }).click();
  const resume = panel(page).getByRole('button', { name: 'Resume capture' });
  await resume.waitFor();
  await page.evaluate(async () => {
    const { capturePaused } = await import('/src/bridge.ts');
    const bridge = window.__dialDevInternals, invoke = bridge.invoke.bind(bridge);
    bridge.invoke = async (cmd, args) => {
      const result = await invoke(cmd, args);
      if (cmd === 'set_capture_paused') {
        capturePaused.value = false;
        await invoke(cmd, { paused: true });
        capturePaused.value = true;
        await new Promise(resolve => { window.releaseResume = resolve; });
      }
      return result;
    };
  });
  await resume.press('Enter');
  await page.waitForFunction(() => !!window.releaseResume);
  await page.evaluate(() => window.releaseResume());
  await panel(page).getByText('Updating…').waitFor({ state: 'hidden' });
  assert.ok(await resume.isVisible());
});

test(`${browserName}: the privacy button names everything in use, including a share in another window`, async t => {
  const page = await preview(t);
  assert.equal(await privacy(page).count(), 0, 'nothing is capturing');
  await page.evaluate(() => {
    window.otherWindow = new BroadcastChannel('dial-live-capture');
    window.otherWindow.postMessage({ type: 'active', surface: 'Companion', id: 'share' });
  });
  await privacy(page).waitFor();
  assert.equal(await privacy(page).getAttribute('title'), 'In use: screen sharing');
  await page.evaluate(() => {
    const { snap, patch } = window.__preview;
    patch({ voice: { ...snap.voice, listening: true } });
  });
  await page.locator('[title="In use: screen sharing, microphone"]').click();
  await row(page, 'Screen sharing', 'Sharing · Companion');
  await row(page, 'Voice microphone', 'Listening');
  await page.evaluate(() => window.otherWindow.postMessage({ type: 'end', id: 'share' }));
  await row(page, 'Screen sharing', 'Off');
  assert.equal(await privacy(page).getAttribute('title'), 'In use: microphone');
});
