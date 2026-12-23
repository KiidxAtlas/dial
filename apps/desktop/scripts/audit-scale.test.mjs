import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: search beyond the initial palette across 3000 chats without switching`, async t => {
  const page = await preview(t, { state: 'idle&sessions=3000', viewport: { width: 400, height: 640 } });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Do not send');
  const original = await page.evaluate(() => window.__preview.snap.sessionId);
  const mod = await page.evaluate(() => /mac/i.test(navigator.platform) ? 'Meta' : 'Control');
  await page.keyboard.press(`${mod}+k`);
  const search = page.getByRole('combobox', { name: 'Search actions and sessions' });
  await search.waitFor();
  const match = page.getByRole('option', { name: /Earlier session 2999:/ });
  assert.equal(await match.count(), 0);
  await search.fill('Earlier session 2999');
  await match.waitFor();
  assert.equal(await search.getAttribute('aria-activedescendant'), await match.getAttribute('id'));
  await search.press('Escape');
  await search.waitFor({ state: 'hidden' });
  assert.equal(await page.evaluate(() => window.__preview.snap.sessionId), original);
  assert.equal(await prompt.inputValue(), 'Do not send');
});

test(`${browserName}: last of 500 changed files remains reachable beside the commit draft`, async t => {
  const page = await preview(t, { viewport: { width: 800, height: 600 } });
  await page.evaluate(() => {
    const p = window.__preview;
    const changes = Array.from({ length: 500 }, (_, i) => {
      const name = `module-${i}.ts`, dir = 'src/';
      return { name, dir, path: `${p.snap.workspace.root}/${dir}${name}`, revision: 1 };
    });
    const backend = window.__dialDevInternals, invoke = backend.invoke.bind(backend);
    backend.invoke = async (cmd, args) => cmd === 'file_git_status'
      ? { repo: true, branch: 'main', nestedRepos: [], files: changes.map(({ dir, name }) => ({ path: dir + name, status: 'M', added: 1, removed: 1, unstaged: true })) }
      : invoke(cmd, args);
    p.patch({ changes });
  });
  const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
  const panel = page.locator('aside.inspector');
  await panel.getByRole('button', { name: 'Changes', exact: true }).click();
  const draft = panel.getByLabel('Commit message');
  await draft.fill('Review before staging');
  const last = panel.getByRole('checkbox', { name: /Stage .*module-499\.ts$/ });
  await last.click({ trial: true });
  assert.equal(await last.isChecked(), false);
  assert.equal(await draft.inputValue(), 'Review before staging');
  assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
});
