import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

async function inspector(t) {
  const page = await preview(t, { viewport: { width: 800, height: 760 } });
  const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
  const panel = page.locator('aside.inspector');
  const select = name => panel.getByRole('button', { name, exact: true }).press('Enter');
  return { page, panel, select };
}

test(`${browserName}: minimum inspector fits long plan paths and all board tools`, async t => {
  const { page, panel, select } = await inspector(t);
  await select('Plan');
  await page.evaluate(() => {
    const task = { text: `Check \`${'folder/'.repeat(22)}file.ts\``, status: 'in_progress' };
    window.__preview.snap = { ...window.__preview.snap, plan: [task] };
  });
  const fits = async element => assert.ok(await element.evaluate(el => el.scrollWidth <= el.clientWidth));
  await panel.getByText(/folder\/.*file\.ts/).first().waitFor();
  await fits(panel.getByRole('listitem'));
  await select('More panels');
  await page.getByRole('menuitem', { name: 'Boards' }).press('Enter');
  const tools = panel.getByRole('tablist', { name: 'Board tools' });
  await fits(tools);
  await tools.getByRole('tab', { name: 'Capture' }).press('Enter');
  await panel.getByRole('tabpanel', { name: 'Capture' }).waitFor();
});

test(`${browserName}: background browser page can retry a failed reveal without navigating again`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.navigations = [];
    ipc.invoke = (cmd, args) => {
      if (cmd === 'browser_show') {
        if (args.url) window.navigations.push(args.url);
        if (!window.viewAvailable) return Promise.reject(new Error('View unavailable'));
      }
      return invoke(cmd, args);
    };
    await invoke('browser_load', { url: 'https://preview.invalid/' });
  });
  await select('Browser');
  const alert = panel.getByRole('alert');
  assert.match(await alert.innerText(), /View unavailable/);
  // ResizeObserver can trigger additional placements; keep failing until the user retries.
  const retry = panel.getByRole('button', { name: 'Try again', exact: true });
  await retry.evaluate(button => button.addEventListener('click', () => { window.viewAvailable = true; }, { capture: true }));
  await retry.press('Enter');
  await alert.waitFor({ state: 'hidden' });
  assert.equal(await panel.getByRole('textbox', { name: 'Address' }).inputValue(), 'https://preview.invalid/');
  assert.deepEqual(await page.evaluate(() => window.navigations), []);
  assert.equal(await page.evaluate(() => window.__preview.calls.filter(c => c === 'browser_load').length), 1);
});

// Each of the four dockable panels can sit below any of the other nine.
for (const dock of ['Files', 'Browser', 'Workers', 'Terminal']) {
  test(`${browserName}: ${dock} stays docked across panel and overlay switches without losing drafts`, async t => {
    const { page, panel, select } = await inspector(t);
    const prompt = page.locator('textarea[data-prompt]');
    const message = panel.getByRole('textbox', { name: 'Commit message' });
    const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
    const overflow = ['Activity', 'Workers', 'Peers', 'App', 'Boards'];
    const open = async name => {
      if (!overflow.includes(name)) return select(name);
      // Wait for the bar to settle after a resize before opening its popup.
      await button('More panels').click();
      await page.getByRole('menuitem', { name, exact: true }).click();
    };
    const button = name => panel.getByRole('button', { name, exact: true });
    const targets = {
      Plan: panel.getByRole('listitem').first(),
      Files: button('README.md'),
      Terminal: button('New shell'),
      Browser: panel.getByRole('textbox', { name: 'Address' }),
      Activity: panel.getByRole('button', { name: /Run cargo test/ }),
      Workers: button('Refresh workers'),
      Peers: button('Refresh peers'),
      App: panel.getByLabel('Guest target'),
      Boards: button('Refresh serial devices'),
      Changes: button('Sync & stash'),
    };
    await prompt.fill('Review the changes');
    await select('Changes');
    await message.fill('Fix the limiter');
    await open(dock);
    await targets[dock].waitFor();
    await button(dock === 'Terminal' ? 'Keep the terminal below the other panels' : `Dock ${dock}`).click();
    const undock = button(dock === 'Terminal' ? 'Show the terminal as its own panel' : `Undock ${dock}`);
    await undock.waitFor();
    let width = 800;
    for (const [name, target] of Object.entries(targets)) {
      if (name === dock) continue;
      width = width === 800 ? 799 : 800;
      await page.setViewportSize({ width, height: 760 });
      await open(name);
      await target.waitFor();
      const label = `${name} over ${dock} at ${width}`;
      const [main, lower] = await Promise.all([target.boundingBox(), undock.boundingBox()]);
      assert.ok(main && lower && main.y + main.height <= lower.y && lower.y + lower.height <= 760, label);
      assert.equal(await panel.evaluate(el => getComputedStyle(el).position === 'absolute'), width < 800, label);
      assert.equal(await prompt.inputValue(), 'Review the changes', label);
    }
    assert.equal(await message.inputValue(), 'Fix the limiter');
    await toggle.press('Enter');
    await panel.waitFor({ state: 'hidden' });
    await prompt.click({ trial: true });
    assert.equal(await prompt.inputValue(), 'Review the changes');
    await toggle.press('Enter');
    await undock.waitFor();
    assert.equal(await message.inputValue(), 'Fix the limiter');
    await undock.press('Enter');
    await targets[dock].waitFor();
    assert.equal(await message.isVisible(), false);
  });
}

test(`${browserName}: Activity inspects output on demand and stops only the reviewed job instance`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.clock.install();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.jobsCalls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || !['list_jobs', 'stop_job'].includes(args.method)) return invoke(cmd, args);
      window.jobsCalls.push(args);
      if (args.method === 'stop_job') {
        window.replaced = true;
        throw new Error('Job instance changed');
      }
      const job = { name: 'build', command: 'cargo test --workspace', status: 'running', running: true };
      if (window.replaced) return { jobs: [job] };
      return {
        jobs: [{ ...job, instance: '123', elapsed_secs: 68, typical_secs: 100, activity: window.progress ?? 'Compiling 12 of 24',
          output: args.params.output ? ['Compiling dial-app'] : undefined }],
        persistent_jobs: [{ name: 'build', status: 'running', lifetime_secs: 3600 }],
      };
    };
  });
  await select('More panels');
  await page.getByRole('menuitem', { name: 'Activity', exact: true }).click();
  const jobs = panel.getByRole('region', { name: 'Background jobs' });
  await jobs.getByText('Compiling 12 of 24').waitFor();
  assert.match(await jobs.innerText(), /1m 8s elapsed · Typically 1m 40s/);
  assert.ok(await page.evaluate(() => window.jobsCalls.every(call => !call.params.output)));
  await page.evaluate(() => { window.progress = 'Compiling 19 of 24'; });
  await page.clock.fastForward(5_100);
  await jobs.getByText('Compiling 19 of 24').waitFor();
  assert.deepEqual(await page.evaluate(() => window.jobsCalls.at(-1).params), {});
  await jobs.getByText(/Persistent · running/).waitFor();
  const summary = jobs.getByRole('button', { name: /build.*running/ });
  await summary.press('Enter');
  await jobs.getByText('Compiling dial-app').waitFor();
  assert.ok(await jobs.evaluate(el => el.scrollWidth <= el.clientWidth));
  const stop = jobs.getByRole('button', { name: 'Stop build' });
  await stop.press('Enter');
  const confirm = page.getByRole('button', { name: 'Stop job', exact: true });
  await confirm.waitFor();
  assert.ok(await page.evaluate(() => window.jobsCalls.every(call => call.method !== 'stop_job')));
  await confirm.press('Enter');
  await jobs.getByText('Job instance changed').waitFor();
  await stop.waitFor({ state: 'detached' });
  assert.equal(await summary.getAttribute('aria-expanded'), 'false');
  assert.doesNotMatch(await jobs.innerText(), /Compiling|elapsed/);
  const calls = await page.evaluate(() => window.jobsCalls);
  assert.deepEqual(calls.filter(call => call.method === 'stop_job'), [
    { ...calls[0], method: 'stop_job', params: { name: 'build', instance: '123' } },
  ]);
});
