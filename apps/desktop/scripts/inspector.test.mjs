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
