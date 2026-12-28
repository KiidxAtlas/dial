// Typed input for a running terminal job: sent to the exact instance, and kept when it is not.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: job input keeps refused text and never moves to a replacement process`, async t => {
  const page = await preview(t, { viewport: { width: 800, height: 760 } });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.inputs = [];
    window.instance = '7';
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || !['list_jobs', 'send_job_input'].includes(args.method)) return invoke(cmd, args);
      if (args.method === 'send_job_input') {
        window.inputs.push(args);
        if (window.refusal) {
          if (window.refusal.code === 'conflict') window.instance = '8';
          throw window.refusal;
        }
        return { name: 'setup', instance: '7', written: 2 };
      }
      const job = { command: './setup', status: 'running', running: true, stop_requested: false };
      return { jobs: [
        { ...job, name: 'setup', instance: window.instance, terminal: true, output: args.params.output ? ['Continue? [y/n]'] : undefined },
        { ...job, name: 'server', instance: '3', terminal: false, stdin: false },
        { ...job, name: 'reader', instance: '4', terminal: false, stdin: true },
      ], persistent_jobs: [] };
    };
  });
  const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
  const panel = page.locator('aside.inspector');
  await panel.getByRole('button', { name: 'More panels', exact: true }).press('Enter');
  await page.getByRole('menuitem', { name: 'Work', exact: true }).click();
  const jobs = panel.getByRole('region', { name: 'Background jobs' });

  await jobs.getByRole('button', { name: /server.*running/ }).press('Enter');
  assert.equal(await jobs.getByRole('textbox').count(), 0);
  await jobs.getByRole('button', { name: /reader.*running/ }).press('Enter');
  await jobs.getByRole('textbox', { name: 'Input for reader' }).fill('line');
  await jobs.getByRole('button', { name: 'Send input to reader' }).click();
  await page.waitForFunction(() => window.inputs.length === 1);
  assert.deepEqual((await page.evaluate(() => window.inputs.splice(0)))[0].params, { name: 'reader', instance: '4', text: 'line', enter: true });
  const summary = jobs.getByRole('button', { name: /setup.*running/ });
  await summary.press('Enter');
  await jobs.getByText('Continue? [y/n]').waitFor();
  const input = jobs.getByRole('textbox', { name: 'Input for setup' });
  await input.fill('y');
  if (process.env.JOB_INPUT_SHOT) await panel.screenshot({ path: process.env.JOB_INPUT_SHOT });
  assert.ok(await jobs.evaluate(el => el.scrollWidth <= el.clientWidth));
  await input.press('Enter');
  await page.waitForFunction(() => window.inputs.length === 1);
  await page.waitForFunction(() => document.querySelector('[aria-label="Input for setup"]')?.value === '');
  const [sent] = await page.evaluate(() => window.inputs);
  assert.deepEqual(sent.params, { name: 'setup', instance: '7', text: 'y', enter: true });
  assert.ok(sent.expectSession.sessionId && sent.expectSession.engineId != null);

  await page.evaluate(() => { window.refusal = { code: 'failed', message: 'deadline exceeded' }; });
  await input.fill('second');
  await jobs.getByRole('button', { name: 'Send input to setup' }).click();
  await jobs.getByRole('alert').filter({ hasText: 'deadline exceeded' }).waitFor();
  assert.equal(await input.inputValue(), 'second');

  await page.evaluate(() => { window.refusal = { code: 'conflict', message: 'another job now uses this name' }; });
  await jobs.getByRole('button', { name: 'Send input to setup' }).click();
  const unsent = jobs.getByRole('textbox', { name: 'Unsent text for setup' });
  await unsent.waitFor();
  assert.equal(await unsent.inputValue(), 'second');
  await summary.press('Enter');
  await input.waitFor();
  assert.equal(await input.inputValue(), '');
  if (process.env.JOB_INPUT_STALE_SHOT) await panel.screenshot({ path: process.env.JOB_INPUT_STALE_SHOT });
  await jobs.getByRole('button', { name: 'Dismiss unsent text for setup' }).click();
  await unsent.waitFor({ state: 'detached' });
  assert.equal((await page.evaluate(() => window.inputs)).length, 3);
});
