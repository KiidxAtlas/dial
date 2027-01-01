import assert from 'node:assert/strict';
import test from 'node:test';
import { preview } from './transcript-preview.mjs';

async function restorePreview(t) {
  const page = await preview(t, { viewport: { width: 440, height: 800 } });
  await page.evaluate(async () => {
    const state = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke;
    window.writes = [];
    state.patch({ historyLoading: true });
    await new Promise(resolve => requestAnimationFrame(resolve));
    ipc.invoke = async (command, args) => {
      if (command !== 'engine_call') return original(command, args);
      const { method, params } = args;
      if (method === 'evidence' && params.action === 'turns') return {
        session_id: state.snap.sessionId,
        turns: [7, 4].map(turn => ({ turn, id: `t${turn}`, label: `Edit ${turn}`, files: ['a', 'b', 'c'], outcome: 'failed', details: [] })),
      };
      if (method === 'checkpoint_diff') return {
        ...params, diff: `@@ -1 +1 @@\n-before${params.turn}\n+after\n`,
        token: `${params.turn}-${params.path}${window.writes.length ? '-new' : ''}`, safe_restore: true,
      };
      if (method === 'restore_checkpoint_files' || method === 'restore_checkpoint_hunk') {
        window.writes.push(params);
        if (window.restoreError) throw new Error(window.restoreError);
        return {};
      }
      return original(command, args);
    };
    state.patch({ historyLoading: false });
  });
  const panel = page.locator('details.recorded');
  await page.locator('.turn-summary .what').last().press('Enter');
  await page.getByRole('button', { name: 'Recorded results & checkpoints…' }).last().press('Enter');
  await panel.locator('summary').filter({ hasText: 'Latest · failed' }).waitFor();
  return { page, panel };
}

test('starting a turn or leaving the chat withdraws a pending restore', async t => {
  const { page, panel } = await restorePreview(t);
  for (const [action, change] of [['Undo hunk', { turnRunning: true }], ['Restore this file', { sessionId: 'next' }]]) {
    await panel.getByRole('button', { name: 'a', exact: true }).click();
    await panel.getByRole('button', { name: action }).click();
    const dialog = page.getByRole('dialog');
    await dialog.waitFor();
    assert.deepEqual(await dialog.locator('button:focus').allTextContents(), ['Cancel']);
    await page.evaluate(fields => window.__preview.patch(fields), change);
    assert.ok(!await dialog.isVisible(), action);
    assert.deepEqual(await page.evaluate(() => window.writes), []);
    if (change.turnRunning) await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
  }
});

async function selectPair(panel) {
  for (const name of ['a', 'b']) {
    await panel.getByRole('button', { name, exact: true }).click();
    await panel.getByRole('checkbox').press('Space');
  }
}

test('failed restore discards the batch and requires fresh review and consent', async t => {
  const { page, panel } = await restorePreview(t);
  await selectPair(panel);
  await page.evaluate(() => { window.restoreError = 'File b changed'; });
  await panel.getByRole('button', { name: /Restore selected files/ }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('button', { name: 'Restore files' }).click();
  await panel.getByRole('alert').filter({ hasText: 'File b changed' }).waitFor();
  assert.equal(await panel.getByRole('button', { name: /Restore|Undo hunk/ }).count(), 0);
  await page.evaluate(() => { window.restoreError = null; });
  await panel.getByRole('button', { name: 'b', exact: true }).click();
  assert.ok(!await panel.getByRole('checkbox').isChecked());
  await panel.getByRole('button', { name: /Restore this file/ }).click();
  await dialog.waitFor();
  assert.equal(await page.evaluate(() => window.writes.length), 1);
  await dialog.getByRole('button', { name: 'Restore file' }).click();
  await page.waitForFunction(() => window.writes.length === 2);
  assert.deepEqual(await page.evaluate(() => window.writes[1].files), [{ path: 'b', token: '7-b-new' }]);
});

test('comparing another checkpoint cannot retarget a selective restore', async t => {
  const { page, panel } = await restorePreview(t);
  await selectPair(panel);
  await panel.getByLabel(/Compare another checkpoint/).selectOption('t4');
  await panel.getByText('Read only', { exact: false }).waitFor();
  await panel.getByRole('button', { name: /Restore selected files \(2\)/ }).click();
  const confirm = page.getByRole('dialog').getByRole('button', { name: 'Restore files' });
  await confirm.waitFor();
  assert.deepEqual(await page.evaluate(() => window.writes), []);
  await confirm.click();
  await page.waitForFunction(() => window.writes.length);
  const writes = await page.evaluate(() => window.writes);
  assert.equal(writes.length, 1);
  assert.equal(writes[0].turn, 7);
  assert.deepEqual(writes[0].files, [{ path: 'a', token: '7-a' }, { path: 'b', token: '7-b' }]);
});

test('failed reads retry the selected checkpoint without exposing stale actions', async t => {
  const page = await preview(t, { viewport: { width: 360, height: 760 } });
  const path = `src/${'long'.repeat(16)}.ts`;
  await page.evaluate(async path => {
    const state = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke;
    state.patch({ historyLoading: true, turnRunning: true });
    await new Promise(resolve => requestAnimationFrame(resolve));
    let loads = 0;
    window.previews = [];
    ipc.invoke = async (command, args) => {
      if (command !== 'engine_call') return original(command, args);
      const { method, params } = args;
      if (method === 'evidence' && params.action === 'turns') {
        if (++loads === 2) return null;
        if (loads === 3) throw new Error('Results offline');
        return { session_id: state.snap.sessionId, turns: [7, 4].map(turn => ({
          turn, id: `t${turn}`, label: `Edit ${turn}`, files: [path], outcome: 'completed', details: [],
        })) };
      }
      if (method === 'checkpoint_diff') {
        window.previews.push([params.turn, params.path]);
        if (window.previews.length % 2) throw new Error('Preview offline');
        return { ...params, diff: `@@ -1 +1 @@\n-before\n+${'x'.repeat(200)}\n`, token: 'review', safe_restore: true };
      }
      return original(command, args);
    };
    state.patch({ historyLoading: false });
  }, path);
  const panel = page.locator('details.recorded');
  await page.locator('.turn-summary .what').last().press('Enter');
  await page.getByRole('button', { name: 'Recorded results & checkpoints…' }).last().press('Enter');
  const turns = panel.getByLabel('Recorded turns (newest first)');
  await turns.selectOption('t4');
  await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
  await panel.getByRole('alert').waitFor();
  const summary = panel.locator('summary');
  await summary.press('Enter');
  assert.match(await summary.innerText(), /Couldn’t load recorded turn results/);
  await summary.press('Enter');
  await page.waitForFunction(() => {
    const retry = document.querySelector('.recorded[open] [role="alert"] button');
    if (!retry) return false;
    const { x, y, width, height } = retry.getBoundingClientRect();
    return document.elementFromPoint(x + width / 2, y + height / 2) === retry;
  });
  const file = panel.getByRole('button', { name: path, exact: true });
  assert.equal(await file.isVisible(), false);
  assert.match(await panel.getByRole('alert').innerText(), /No turn history received/);
  await panel.getByRole('button', { name: 'Reload results' }).press('Enter');
  await panel.getByRole('alert').filter({ hasText: 'Results offline' }).waitFor();
  assert.ok(await summary.evaluate(el => el === document.activeElement));
  await panel.getByRole('button', { name: 'Reload results' }).press('Enter');
  await file.waitFor();
  assert.ok(await summary.evaluate(el => el === document.activeElement));
  assert.match(await summary.innerText(), /Latest · completed/);
  assert.equal(await turns.inputValue(), 't4');
  await file.press('Enter');
  await panel.getByRole('button', { name: 'Retry preview' }).press('Enter');
  await panel.getByLabel(/Compare another checkpoint/).selectOption('t7');
  await panel.getByRole('button', { name: 'Retry comparison' }).press('Enter');
  await panel.getByText(/Read only/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.previews), [4, 4, 7, 7].map(turn => [turn, path]));
  // Reduced motion still runs 0.01ms transitions, so the panel's padding can lag by a frame.
  await page.waitForFunction(() => { const el = document.querySelector('.recorded'); return el.scrollWidth <= el.clientWidth; });
});
