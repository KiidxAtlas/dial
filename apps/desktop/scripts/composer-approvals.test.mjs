import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

test(`${name}: approval keys respect focus, worker changes and outstanding decisions`, async t => {
  const page = await preview(t, { viewport: { width: 820, height: 800 }, ready: 'textarea[data-prompt]' });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.waitFor();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.decisions = [];
    ipc.invoke = (cmd, args) => {
      if (cmd !== 'approve') return invoke(cmd, args);
      window.decisions.push([args.approvalId, args.decision]);
      return Promise.resolve(); // Approval removal arrives in a separate snapshot.
    };
  });
  const show = async (ids, worker = 11) => {
    await page.evaluate(([ids, engineId]) => window.__preview.patch({ engineId, turnRunning: true, platform: 'linux',
      approvals: ids.map(approvalId => ({ approvalId, tool: 'monitor', summary: `Watch ${approvalId} on ${engineId}`,
        preview: { session: 'Monitor calls', project: 'Monitor calls' } })) }), [ids, worker]);
    await page.getByText(`Watch ${ids[0]} on ${worker}`, { exact: true }).first().waitFor();
  };
  const decisions = () => page.evaluate(() => window.decisions);
  const allow = page.getByRole('button', { name: 'Allow once' });
  await prompt.focus();
  await show(['start']);
  assert.ok(await prompt.evaluate(el => el === document.activeElement));
  await prompt.fill('unsent');
  await show(['a']);
  assert.ok(await prompt.evaluate(el => el === document.activeElement));
  await page.keyboard.press('Control+Backspace');
  assert.deepEqual(await decisions(), []);
  await prompt.fill('');
  await page.getByRole('button', { name: 'Always allow…' }).click();
  await page.getByRole('button', { name: 'For this project' }).waitFor();
  await show(['a'], 12);
  await page.getByRole('button', { name: 'For this project' }).waitFor({ state: 'hidden' });
  await allow.focus();
  await page.keyboard.down('Enter');
  await show(['b'], 12);
  await allow.focus();
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  assert.deepEqual(await decisions(), [['a', 'allow']]);
  await page.keyboard.down('Control');
  await page.keyboard.down('Backspace');
  await show(['c', 'd'], 12);
  await page.keyboard.down('Backspace');
  await page.keyboard.up('Backspace');
  await page.keyboard.up('Control');
  assert.deepEqual(await decisions(), [['a', 'allow'], ['b', 'deny']]);
  await page.getByRole('button', { name: 'Allow all 2 once' }).click();
  await show(['d'], 12);
  assert.ok(await allow.isDisabled());
  await page.keyboard.press('Control+Backspace');
  assert.deepEqual(await decisions(), [['a', 'allow'], ['b', 'deny'], ['c', 'allow'], ['d', 'allow']]);
  await show(['d'], 13);
  assert.ok(await allow.isEnabled());
});

test(`${name}: reviewing distinct grant scopes at narrow widths is not a decision`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 360, height: 540 }, ready: '.card.question', reducedMotion: 'no-preference' });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.decisions = [];
    ipc.invoke = (cmd, args) => {
      if (cmd !== 'approve') return invoke(cmd, args);
      window.decisions.push(args.decision);
      return Promise.resolve();
    };
    window.__preview.patch({ question: null, turnRunning: true, approvals: [{ approvalId: 'watch', tool: 'monitor',
      summary: 'Watch site.log', preview: { session: 'Monitor site.log', project: 'Monitor all logs' } }] });
  });
  const card = page.getByRole('region', { name: 'Permission request' });
  const stop = page.locator('.send-group').getByRole('button', { name: /Stop/ });
  await card.waitFor();
  assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
  const toggle = card.getByRole('button', { name: 'Always allow…' });
  await toggle.press('Enter');
  const nextButton = name === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
  await page.keyboard.press(nextButton);
  const session = card.getByRole('button', { name: /For this session.*Monitor site.log/ });
  assert.ok(await session.evaluate(el => document.activeElement === el));
  const project = card.getByRole('button', { name: /For this project.*Monitor all logs/ });
  await page.keyboard.press(nextButton);
  assert.ok(await project.evaluate(el => document.activeElement === el));
  assert.ok(await card.evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().top >= 0));
  assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
  await page.keyboard.press('Escape');
  assert.ok(await toggle.evaluate(el => document.activeElement === el));
  assert.deepEqual(await page.evaluate(() => window.decisions), []);
});

test(`${name}: competing permission scopes and a question leave Stop reachable`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 360, height: 540 }, ready: '.question .option' });
  const input = page.locator('.question input.custom');
  await input.fill('Keep this draft');
  await page.evaluate(() => window.__preview.patch({ approvals: [{ approvalId: 'watch', tool: 'monitor',
    summary: 'Watch site.log', preview: { session: 'Monitor site.log', project: 'Monitor all logs' } },
    { approvalId: 'edit', tool: 'edit', summary: 'Update config.json' }] }));
  const toggle = page.getByRole('button', { name: 'Always allow…' });
  await toggle.waitFor();
  const stop = page.locator('.send-group').getByRole('button', { name: /Stop/ });
  const visible = async () => {
    assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
    assert.ok(await page.locator('.question .items').evaluate(el => el.clientHeight >= 60));
    await stop.click({ trial: true });
    await page.getByRole('button', { name: 'Deny', exact: true }).click({ trial: true });
  };
  await visible();
  const queued = page.getByText('Update config.json');
  assert.ok(await queued.evaluate(el => el.getBoundingClientRect().bottom <=
    el.closest('.request-details').getBoundingClientRect().bottom + 1), 'show the queued request alongside Allow all');
  await toggle.press('Enter');
  await page.getByRole('button', { name: /For this project/ }).waitFor();
  await visible();
  assert.equal(await queued.count(), 0);
  assert.equal(await page.getByRole('button', { name: /Allow all/ }).count(), 0);
  await page.evaluate(() => window.__preview.patch({ approvals: [] }));
  await page.locator('.approval').waitFor({ state: 'hidden' });
  assert.equal(await input.inputValue(), 'Keep this draft');
  await page.getByRole('button', { name: 'Next', exact: true }).click({ trial: true });
});
