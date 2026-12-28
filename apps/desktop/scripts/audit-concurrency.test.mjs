import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: chat inbox shows each waiting, failed or completed chat once and Escape returns to all`, async t => {
  const page = await preview(t, { state: 'idle&sessions=10', viewport: { width: 1200, height: 640 } });
  await page.evaluate(async () => {
    const p = window.__preview;
    const { commands } = await import('/src/commands.ts');
    const sessions = ['done', 'running', 'failed', 'needsAnswer'].map((activity, i) => ({
      ...p.snap.sessions[0], id: `inbox-${i}`, title: `Chat ${activity}`, activity,
      selected: i === 0, empty: false, running: i === 1 || i === 3, waiting: i === 3, pinned: i === 3,
    }));
    p.patch({ sessions });
    commands(p.snap).find(c => c.id === 'chat-inbox').run();
  });
  const filter = page.getByLabel('Filter chat titles');
  await filter.waitFor();
  assert.equal(await filter.inputValue(), 'Inbox');
  const chats = page.getByRole('navigation', { name: 'Chats' }).locator('.session');
  assert.deepEqual(await chats.locator('.chat-title').allTextContents(), ['Chat needsAnswer', 'Chat failed', 'Chat done']);
  await page.getByRole('textbox', { name: 'Search chats' }).press('Escape');
  await chats.filter({ hasText: 'Chat running' }).waitFor();
});

test(`${browserName}: a thousand running chats leave room for recents, attention and search`, async t => {
  const page = await preview(t, { state: 'idle&sessions=1010', viewport: { width: 1200, height: 640 } });
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ sessions: p.snap.sessions.map(s => {
      const n = Number(s.id.split('preview-many-')[1]);
      return n >= 10 ? { ...s, running: true, activity: 'running' } : s;
    }) });
  });
  const list = page.getByRole('navigation', { name: 'Chats' });
  const more = list.getByRole('button', { name: /Show more chats/ });
  await more.waitFor();
  const running = list.locator('.session.busy');
  const initial = await running.count();
  assert.ok(initial > 0 && initial < 100);
  await list.locator('.session.selected').waitFor();
  await more.press('Enter');
  assert.equal(await running.count(), initial + 30);
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ sessions: p.snap.sessions.map(s => s.id === 'preview-many-1009'
      ? { ...s, waiting: true, activity: 'needsAnswer' } : s) });
  });
  await list.locator('.session.waiting').filter({ hasText: 'Earlier session 1009:' }).waitFor();
  await page.getByRole('button', { name: 'Search chats', exact: true }).press('Enter');
  await page.getByRole('textbox', { name: 'Search chats' }).fill('Earlier session 1008:');
  await running.filter({ hasText: 'Earlier session 1008:' }).waitFor();
  assert.equal(await running.count(), 1);
});

test(`${browserName}: inspect the last of 500 concurrent jobs without loading output up front`, async t => {
  const page = await preview(t, { viewport: { width: 800, height: 640 } });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.outputRequests = 0;
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || args.method !== 'list_jobs') return invoke(cmd, args);
      if (args.params.output) window.outputRequests++;
      return { persistent_jobs: [], jobs: Array.from({ length: 500 }, (_, i) => ({
        name: `build-${i}`, instance: String(i + 1), command: `test ${i}`, status: 'running', running: true,
        output: args.params.output ? [`Building module ${i}`] : undefined,
      })) };
    };
  });
  const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
  await page.getByRole('button', { name: 'More panels', exact: true }).press('Enter');
  await page.getByRole('menuitem', { name: 'Work', exact: true }).press('Enter');
  const jobs = page.getByRole('region', { name: 'Background jobs' });
  const last = jobs.getByRole('button', { name: /build-499.*running/ });
  await last.waitFor();
  assert.equal(await page.evaluate(() => window.outputRequests), 0);
  await last.press('Enter');
  await jobs.getByText('Building module 499', { exact: true }).waitFor();
  assert.equal(await jobs.getByLabel('Recent output').count(), 1);
  await jobs.getByRole('button', { name: 'Stop build-499' }).click({ trial: true });
});

test(`${browserName}: a streaming reply, draft and Stop share a compact viewport`, async t => {
  // Model the CSS space available at 200% on a 640 × 720 display, not native zoom.
  const page = await preview(t, { viewport: { width: 320, height: 360 }, deviceScaleFactor: 2 });
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ turnRunning: true, entriesFrom: p.snap.entries.length, entriesTail: [
      { kind: 'assistant', text: 'The first result is ready.', streaming: true, reasoning: '', abandoned: false },
    ] });
  });
  const prompt = page.locator('textarea[data-prompt]');
  const stop = page.locator('.send-group').getByRole('button', { name: /Stop/ });
  const answer = page.getByText('The first result is ready.', { exact: true });
  await prompt.fill('Still typing');
  for (const el of [answer, prompt, stop]) {
    await el.waitFor();
    await page.waitForFunction(node => {
      const { left, right, top, bottom } = node.getBoundingClientRect();
      return left >= 0 && right <= innerWidth && top >= 0 && bottom <= innerHeight &&
        node.contains(document.elementFromPoint((left + right) / 2, (top + bottom) / 2));
    }, await el.elementHandle());
  }
  await stop.click({ trial: true });
  assert.equal(await prompt.inputValue(), 'Still typing');
});
