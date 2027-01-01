import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: live research becomes cited findings and local receipts, not automatic writes`, async t => {
  const page = await preview(t, { viewport: { width: 390, height: 850 } });
  await page.evaluate(() => {
    const state = window.__preview;
    const tool = { kind: 'tool', activity: 'webSearch', label: 'Search the web', target: 'SQLite WAL concurrency',
      changedPaths: [], images: [], facts: [], state: 'succeeded', check: false };
    const results = [
      ['Write-Ahead Logging', 'sqlite.org/wal.html', 'Readers do not block writers.', 'primary'],
      ['Isolation in SQLite', 'sqlite.org/isolation.html', 'Transactions are serializable.', 'implementations'],
      ['Concurrency limits', 'example.org/limits', 'There can be only one writer at a time.', 'counterevidence'],
    ].map(([title, url, snippet, branch]) => ({title, url: `https://${url}`, snippet, origin: { provider: 'exa', branch, cached: false }}));
    state.snap = { ...state.snap, entriesFrom: 0, turnRunning: true, entries: [
      { kind: 'user', text: 'Can we enable WAL for concurrent reads?', images: 0 },
      { ...tool, key: 'sources', search: { provider: 'exa', cached: false, intent: 'research', results } },
      { ...tool, key: 'pending', state: 'running', target: 'WAL network storage' },
    ] };
  });
  const live = page.locator('.investigation');
  await live.locator('summary').first().press('Enter');
  await live.getByText('WAL network storage').waitFor();
  await live.getByRole('button', { name: 'Limitations · 1' }).click();
  assert.equal(await live.getByRole('link').count(), 1);
  await live.getByRole('link', { name: 'Concurrency limits' }).waitFor();
  assert.ok(await live.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
  await page.evaluate(() => {
    const state = window.__preview;
    const pending = state.snap.entries[2];
    state.snap = { ...state.snap, turnRunning: false, entries: [...state.snap.entries.slice(0, 2),
      { ...pending, state: 'failed' },
      { ...pending, key: 'test', activity: 'run', label: 'Test', state: 'failed', check: true, outcome: 'checkFailed', target: 'cargo test wal' },
      { kind: 'assistant', text: 'Readers can proceed during writes in [WAL mode](https://sqlite.org/wal.html).', reasoning: '', streaming: false },
    ] };
  });
  await live.waitFor({ state: 'detached' });
  const answer = page.locator('.answer-sources');
  await answer.locator('summary').first().press('Enter');
  await answer.getByRole('button', { name: 'Findings' }).click();
  await answer.getByText('Readers can proceed during writes in WAL mode.').waitFor();
  assert.equal(await answer.locator('.edge').count(), 1);
  await answer.getByRole('button', { name: 'Project', exact: true }).click();
  await answer.getByText('Failed', { exact: true }).waitFor();
  await answer.getByRole('button', { name: 'Research & Build…' }).click();
  assert.match(await page.locator('textarea[data-prompt]').inputValue(), /baseline/);
  assert.equal(await page.evaluate(() => window.__preview.snap.turnRunning), false);
});
