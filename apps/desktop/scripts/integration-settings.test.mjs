import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

async function settings(t, tab, install, fixture) {
  const page = await preview(t);
  await page.evaluate(install, fixture);
  await page.evaluate(async tab => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = tab;
    ui.settingsOpen = true;
  }, tab);
  return page;
}

for (const backend of ['semantic', 'provenance']) {
  test(`${browserName}: ${backend} fact search keeps scope and offers only supported corrections`, async t => {
    const page = await settings(t, 'memory', backend => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.factWrites = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd !== 'engine_call' || args.method !== 'memory') return invoke(cmd, args);
        const { command } = args.params;
        const fact = { id: 4, ref: 'user:4', revision: 7, content: 'Use npm', source: 'review', scope: 'global' };
        if (backend === 'semantic') fact.automaticRecall = { rank: 2, terms: ['npm'] };
        if (command === 'view') return { backend, view: { banks: [] } };
        if (command === 'status') return {};
        if (command === 'search npm') return backend === 'semantic' ? { items: [fact], mode: 'lexical' } : { entries: [fact] };
        window.factWrites.push(command);
        return { backend, scope: 'global' };
      };
    }, backend);
    if (backend === 'provenance') await page.getByText(/correct a saved project fact/).waitFor();
    const query = page.getByLabel('Search memory', { exact: true });
    await query.fill('npm');
    await query.press('Enter');
    await page.getByText(/Everywhere · .*revision 7 · review/).waitFor();
    if (backend === 'semantic') await page.getByText(/Recalled.*#2.*npm/).waitFor();
    const edit = page.getByRole('button', { name: 'Edit', exact: true });
    if (backend === 'semantic') {
      await edit.press('Enter');
      const input = page.getByLabel('Edit fact');
      await input.fill('Use pnpm');
      await input.press('Enter');
      await input.waitFor({ state: 'hidden' });
      await page.getByRole('switch', { name: 'Remember everywhere' }).click();
      const draft = page.getByLabel('Fact to remember');
      await draft.fill('Prefer short reviews');
      await draft.press('Enter');
      await page.waitForFunction(() => window.factWrites.length === 2);
      assert.deepEqual(await page.evaluate(() => window.factWrites), ['update user:4 7 Use pnpm', 'save-global Prefer short reviews']);
    } else {
      assert.equal(await edit.count(), 0);
      assert.equal(await page.getByLabel('Fact to remember').count(), 0);
    }
  });
}

test(`${browserName}: a connector retest replaces the failure on only that server`, async t => {
  const page = await settings(t, 'extensions', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    let attempts = 0;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'list_extensions') return {
        mcp: ['work', 'other'].map(id => ({ id, origin: 'installed', state: 'enabled' })),
      };
      if (cmd === 'engine_call' && args.method === 'extension_action' && args.params.intent.op === 'test_mcp') {
        if (!attempts++) throw 'Sign in required';
        return { ok: true, message: `${args.params.intent.id} connected with 2 tool(s): mcp__work__read, mcp__work__list` };
      }
      return invoke(cmd, args);
    };
  });
  const row = page.locator('.connector-row', { hasText: 'work' });
  const manage = row.getByRole('button', { name: 'Manage work', exact: true });
  const check = page.getByRole('menuitem', { name: 'Test connection', exact: true });
  await manage.press('Enter');
  await check.press('Enter');
  await row.getByRole('alert').filter({ hasText: 'Sign in required' }).waitFor();
  await manage.click();
  await check.click();
  await row.getByRole('status').filter({ hasText: 'work connected with 2 tool(s): mcp__work__read, mcp__work__list' }).waitFor();
  assert.equal(await row.getByRole('alert').count(), 0);
  assert.equal(await page.locator('.connector-row [role=status]').count(), 1);
});

test(`${browserName}: undoing the last project hook never creates a global hook`, async t => {
  const page = await settings(t, 'integrations', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.writes = [];
    let hooks = [{ event: 'stop', command: ['guard'], timeout_secs: 30, fails_closed: false }];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call') return invoke(cmd, args);
      if (args.method === 'list_hooks') return { hooks, events: ['stop'] };
      if (args.params.key !== 'hooks') return invoke(cmd, args);
      if (args.method === 'get_settings') return hooks.length ? { scope: 'project' } : {};
      window.writes.push([args.method, args.params.scope]);
      hooks = args.params.value ?? [];
      return { saved: true };
    };
  });
  await page.locator('.s-row', { hasText: 'guard' }).getByRole('button', { name: 'Remove' }).click();
  await page.getByText('No hooks', { exact: true }).waitFor();
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await page.waitForFunction(() => window.writes.length === 2);
  assert.deepEqual(await page.evaluate(() => window.writes), [['reset_setting', 'project'], ['set_setting', 'project']]);
});

test(`${browserName}: a network relay with a localhost prefix still requires consent`, async t => {
  const page = await settings(t, 'integrations', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.starts = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'relay' && args.action === 'start') window.starts.push(args.bind);
      return invoke(cmd, args);
    };
  });
  const relay = page.locator('.s-group', { hasText: 'Collaboration relay' });
  await relay.getByLabel('Relay address').fill('localhost.example:7331');
  await relay.getByRole('button', { name: 'Start' }).click();
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  assert.deepEqual(await page.evaluate(() => window.starts), []);
});
