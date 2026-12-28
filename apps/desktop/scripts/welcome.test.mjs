import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const checked = { state: 'checked', status: { current: '1.2.3' } };

/** Open Welcome with `engine` as the engine check's answer and `recent` as the recent projects. */
async function welcome(t, engine, { recent = [], theme = 'dark', width = 960 } = {}) {
  const page = await preview(t, { state: `empty&theme=${theme}`, viewport: { width, height: 760 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(async ({ engine, recent }) => {
    const { updates } = await import('/src/updates.ts');
    const { loadRecentProjects } = await import('/src/projects.ts');
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.calls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'recent_workspaces') return recent;
      if (cmd === 'engine_update_check') { window.calls.push(cmd); return window.engine; }
      if (cmd === 'create_sample_project') { window.calls.push(cmd); return '/home/me/dial-sample'; }
      if (cmd === 'open_workspace') { window.calls.push(`${cmd} ${args.path}`); return null; }
      return invoke(cmd, args);
    };
    window.engine = engine;
    updates.engine = null;
    window.__preview.patch({ workspace: null, model: null, sessions: [], connection: { state: 'none' } });
    await loadRecentProjects();
  }, { engine, recent });
  const panel = page.locator('.welcome');
  await panel.waitFor();
  return { page, panel };
}

test(`${browserName}: Welcome checks the engine by itself and leads to a project`, async t => {
  const { page, panel } = await welcome(t, checked);
  await panel.getByText('Dial 1.2.3 is installed.').waitFor();
  assert.equal(await panel.locator('.btn-primary').count(), 1, 'one main action');
  await panel.getByRole('button', { name: 'Try a sample project' }).press('Enter');
  await page.waitForFunction(() => window.calls.length >= 3);
  assert.deepEqual(await page.evaluate(() => window.calls), ['engine_update_check', 'create_sample_project', 'open_workspace /home/me/dial-sample']);
});

test(`${browserName}: Welcome puts a missing or failing engine first`, async t => {
  const { page, panel } = await welcome(t, { state: 'missing', error: 'none' });
  await panel.getByRole('button', { name: 'Install Desktop copy' }).waitFor();
  assert.deepEqual(await panel.locator('.btn-primary').allInnerTexts(), ['Install Desktop copy']);
  await page.evaluate(async () => { (await import('/src/updates.ts')).updates.engine = { state: 'failed', error: 'offline' }; window.engine = { state: 'checked', status: { current: '2.0.0' } }; });
  await panel.getByRole('button', { name: 'Check again' }).click();
  await panel.getByText('Dial 2.0.0 is installed.').waitFor();
});

test(`${browserName}: Welcome drops the steps for someone with recent projects`, async t => {
  const recent = [{ root: '/work/api', display: '~/work/api', name: 'api' }];
  const { panel } = await welcome(t, checked, { recent });
  await panel.locator('.steps').waitFor({ state: 'detached' });
  await panel.getByRole('button', { name: 'Open folder…' }).waitFor();
  await panel.getByRole('button', { name: 'Connect a model' }).waitFor();
});

for (const theme of ['light', 'dark']) for (const width of [960, 360]) {
  test(`${browserName}: Welcome fits ${width}px in ${theme}`, async t => {
    const { page, panel } = await welcome(t, { state: 'missing', error: 'none' }, { theme, width });
    await panel.getByRole('button', { name: 'Install Desktop copy' }).waitFor();
    assert.equal(await panel.evaluate(el => el.scrollWidth <= el.clientWidth), true);
    if (process.env.DIAL_SHOTS) await page.screenshot({ path: `${process.env.DIAL_SHOTS}/welcome-${theme}-${width}.png` });
  });
}
