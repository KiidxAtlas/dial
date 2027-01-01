// Uses the browser preview fixtures: node scripts/ui-preview.mjs --fixtures
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

const browserName = process.env.DIAL_UI_BROWSER ?? 'chromium';
const browserType = { chromium, webkit }[browserName];
assert.ok(browserType, `Unknown UI test browser: ${browserName}`);

test(`${browserName}: active chats expose scoped receipts without enabling checkpoint actions`, async () => {
  const server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  let browser;
  try {
    await server.listen();
    browser = await browserType.launch();
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    page.setDefaultTimeout(5000);
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=idle`);
    const picker = page.locator('.picker .trigger');
    await picker.waitFor();
    const scope = await page.evaluate(() => {
      const preview = window.__preview;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const turn = (id, label, files, outcome = 'completed') => ({ id, label, outcome, turn: files.length ? 2 : null, files, details: [`Recorded ${label} details`], step_limit: false });
      const turns = [turn('recent', 'Recent turn', []), turn('earlier', 'Earlier turn', ['review.txt'])];
      window.receiptReads = [];
      ipc.invoke = async (command, args) => {
        if (command !== 'engine_call') return invoke(command, args);
        const { method, params, workspaceRoot, expectSession } = args;
        const { sessionId, model, turnRunning } = preview.snap;
        const kind = method === 'evidence' ? params.action : method;
        if (['goal', 'turns', 'model_request', 'checkpoint_diff', 'restore_checkpoint_files'].includes(kind)) {
          window.receiptReads.push({ kind, workspaceRoot, expectSession, running: turnRunning });
          if (kind === 'goal') return { goal: { goal: { id: 'goal', objective: 'Preserve the receipts', status: 'paused', token_budget: 2000, tokens_used: 1999 } } };
          if (kind === 'turns') return { session_id: sessionId, turns: turnRunning ? turns : [
            { ...turn('next', 'Just finished', [], 'interrupted'), details: ['Changed: test.ts', 'Checks: stale', 'Blocked: private task', 'Effects: unknown'] }, ...turns] };
          if (kind === 'model_request') return { session_id: sessionId, last_request: { provider: model.provider, model: model.modelId, succeeded: true } };
          if (kind === 'checkpoint_diff') return { path: 'review.txt', turn: 2, diff: '@@ -1 +1 @@\n-before\n+after\n', token: 'file-token', safe_restore: true };
          return {};
        }
        return invoke(command, args);
      };
      const { workspace, sessionId, engineId } = preview.snap;
      preview.patch({ engineId: engineId + 1, turnRunning: true });
      return { workspaceRoot: workspace.root, expectSession: { sessionId, engineId: engineId + 1 } };
    });

    await page.getByRole('button', { name: /Goal paused: Preserve the receipts.*1\D?999 of 2\D?000 tokens/ }).waitFor();
    await picker.click();
    await page.waitForFunction(() => document.querySelector('.picker .trigger')?.title.includes('Last observed request succeeded'));
    await page.keyboard.press('Escape');
    assert.match(await picker.getAttribute('title'), /Last observed request succeeded/);

    const results = page.locator('details.recorded');
    await page.locator('.turn-summary .what').last().press('Enter');
    await page.getByRole('button', { name: 'Recorded results & checkpoints…' }).last().press('Enter');
    const selection = results.getByRole('combobox', { name: 'Recorded turns (newest first)' });
    await selection.selectOption('earlier');
    await results.getByText('Recorded details', { exact: true }).click();
    await results.getByText('Recorded Earlier turn details').waitFor();
    const file = results.getByRole('button', { name: 'review.txt', exact: true });
    assert.equal(await file.isDisabled(), true);
    assert.deepEqual(await page.evaluate(() => window.receiptReads.toSorted((a, b) => a.kind.localeCompare(b.kind))),
      ['goal', 'model_request', 'turns'].map(kind => ({ kind, ...scope, running: true })));

    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await results.locator('> summary').getByText(/interrupted/).waitFor();
    assert.equal(await selection.inputValue(), 'earlier');
    assert.equal(await file.isEnabled(), true);
    const recovery = page.getByRole('region', { name: 'Resume interrupted work' });
    assert.equal(await recovery.isVisible(), false, 'respect earlier selection');
    await results.locator('> summary').click();
    await page.setViewportSize({ width: 480, height: 720 });
    await recovery.getByText('Checks: stale').waitFor();
    await recovery.getByText('Blocked: private task').waitFor();
    await recovery.getByText('Effects: unknown').waitFor();
    const prompt = page.locator('textarea[data-prompt]');
    await prompt.fill('Keep my notes');
    const add = recovery.getByRole('button', { name: 'Add recovery review to draft' });
    assert.ok(await recovery.evaluate(el => el.scrollWidth <= el.clientWidth));
    await add.press('Enter');
    await page.waitForFunction(() => document.activeElement?.matches('textarea[data-prompt]'));
    const draft = await prompt.inputValue();
    assert.match(draft, /^Keep my notes\n\nReview/);
    assert.ok(!draft.includes('private task'));
    assert.equal(await add.isDisabled(), true);
    await page.setViewportSize({ width: 1280, height: 720 });
    await results.locator('> summary').click();
    await file.click();
    await results.getByRole('button', { name: 'Restore this file to before the turn…' }).click();
    const confirmation = page.getByRole('dialog', { name: 'Restore checkpointed file' });
    await confirmation.waitFor();
    const restore = await confirmation.getByRole('button', { name: 'Restore file', exact: true }).elementHandle();
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    await confirmation.waitFor({ state: 'hidden' });
    // The stale decision is withdrawn. Even a queued click on its old control must be inert.
    await restore.evaluate(button => button.click());
    await restore.dispose();
    assert.equal(await selection.inputValue(), 'earlier');
    assert.equal(await page.locator('.recovery').count(), 0);
    assert.equal(await file.isDisabled(), true);
    assert.equal(await results.getByRole('button', { name: 'Undo hunk' }).count(), 0);
    assert.equal(await page.evaluate(() => window.receiptReads.some(call => call.kind === 'restore_checkpoint_files')), false);
  } finally {
    try { await browser?.close(); }
    finally { await server.close(); }
  }
});
