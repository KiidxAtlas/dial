import assert from 'node:assert/strict';
import test from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

test('comparing another checkpoint cannot retarget a selective restore', async t => {
  const server = await createServer({ server: { host: '127.0.0.1', port: 0, hmr: false, watch: null } });
  t.after(() => server.close());
  await server.listen();
  const browser = await ({ chromium, webkit }[process.env.DIAL_UI_BROWSER ?? 'chromium']).launch();
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 440, height: 800 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(6000);
  await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=idle`);
  await page.locator('.topbar').waitFor();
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
        token: `${params.turn}-${params.path}`, safe_restore: true,
      };
      if (method === 'restore_checkpoint_files') { window.writes.push(params); return {}; }
      return original(command, args);
    };
    state.patch({ historyLoading: false });
  });
  const panel = page.locator('details.recorded');
  await panel.locator('summary').click();
  for (const name of ['a', 'b']) {
    await panel.getByRole('button', { name, exact: true }).click();
    await panel.getByRole('checkbox').press('Space');
  }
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
