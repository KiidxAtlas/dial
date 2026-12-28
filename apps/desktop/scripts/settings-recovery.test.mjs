import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

/** Open one Settings page after `install` has replaced the backend calls it needs. */
async function settingsPage(t, tab, install) {
  const page = await preview(t);
  await page.evaluate(install);
  await page.evaluate(async tab => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = tab;
    ui.settingsOpen = true;
  }, tab);
  return { page, settings: page.getByRole('dialog', { name: 'Settings' }) };
}

function editableHooks() {
  const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
  const hook = name => ({ event: 'stop', command: [name], timeout_secs: 0, fails_closed: false });
  window.hooks = [hook('first'), hook('second'), hook('third')];
  window.saves = 0;
  ipc.invoke = async (cmd, args) => {
    if (cmd === 'engine_call' && args.method === 'list_hooks') return { events: ['stop'], hooks: structuredClone(window.hooks) };
    if (cmd === 'engine_call' && args.method === 'set_setting' && args.params.key === 'hooks') {
      // Real IPC sends JSON, never the page's reactive objects.
      window.hooks = JSON.parse(JSON.stringify(args.params.value)).map(h => ({ timeout_secs: 0, fails_closed: false, ...h }));
      window.saves++;
      return { saved: true };
    }
    return invoke(cmd, args);
  };
}
const commands = page => page.evaluate(() => window.hooks.map(h => h.command[0]));
async function removeSecond(page, settings) {
  await settings.getByText('second', { exact: false }).first().waitFor();
  await settings.locator('.s-row', { hasText: 'second' }).getByRole('button', { name: 'Remove' }).click();
  await page.waitForFunction(() => window.saves === 1);
  assert.deepEqual(await commands(page), ['first', 'third']);
}

test(`${browserName}: Undo puts a removed hook back in its place`, async t => {
  const { page, settings } = await settingsPage(t, 'integrations', editableHooks);
  await removeSecond(page, settings);
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await page.waitForFunction(() => window.saves === 2);
  assert.deepEqual(await commands(page), ['first', 'second', 'third']);
});

test(`${browserName}: Undo leaves hooks alone when they changed since`, async t => {
  const { page, settings } = await settingsPage(t, 'integrations', editableHooks);
  await removeSecond(page, settings);
  await page.evaluate(() => { window.hooks.pop(); });
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await page.getByText('Hooks changed since, so the removed one was not put back.').first().waitFor();
  assert.deepEqual(await commands(page), ['first']);
  assert.equal(await page.evaluate(() => window.saves), 1);
});

function editableHosts() {
  const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
  window.hosts = { box: { host: '10.0.0.5', user: 'me', port: 2222, key: '~/.ssh/box' } };
  window.hostWrites = [];
  ipc.invoke = async (cmd, args) => {
    if (cmd !== 'engine_call') return invoke(cmd, args);
    const { method, params } = args, name = params?.key?.replace('ssh_hosts.', '');
    if (method === 'ssh_hosts') return { hosts: Object.entries(window.hosts).map(([name, h]) => ({ name, origin: 'dial', source: null, ...h })) };
    if (!params?.key?.startsWith('ssh_hosts.')) return invoke(cmd, args);
    if (method === 'get_settings') return { key: params.key, value: window.hosts[name], scope: 'project' };
    window.hostWrites.push(JSON.parse(JSON.stringify({ method, ...params })));
    if (method === 'reset_setting') delete window.hosts[name];
    if (method === 'set_setting') window.hosts[name] = JSON.parse(JSON.stringify(params.value));
    return { saved: true };
  };
}
async function removeBox(page, settings) {
  await settings.locator('.s-row', { hasText: 'me@10.0.0.5:2222' }).getByRole('button', { name: 'Remove' }).click();
  await page.waitForFunction(() => window.hostWrites.length === 1 && !window.hosts.box);
}

test(`${browserName}: Undo puts a removed SSH host back in the layer it came from`, async t => {
  const { page, settings } = await settingsPage(t, 'integrations', editableHosts);
  await removeBox(page, settings);
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await settings.getByText('me@10.0.0.5:2222', { exact: false }).first().waitFor();
  assert.deepEqual(await page.evaluate(() => window.hostWrites[1]), { method: 'set_setting', key: 'ssh_hosts.box', scope: 'project',
    value: { host: '10.0.0.5', user: 'me', port: 2222, key: '~/.ssh/box' } });
});

test(`${browserName}: Undo never replaces an SSH host added again under the same name`, async t => {
  const { page, settings } = await settingsPage(t, 'integrations', editableHosts);
  await removeBox(page, settings);
  await page.evaluate(() => { window.hosts.box = { host: 'other' }; });
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await page.getByText('Hosts changed since, so box was not put back.').first().waitFor();
  assert.deepEqual(await page.evaluate(() => window.hosts.box), { host: 'other' });
});

test(`${browserName}: Undo puts a removed check back with its timeout`, async t => {
  const { page, settings } = await settingsPage(t, 'checks', () => {
    window.__projectChecks = { calls: [], configured: [{ name: 'tests', command: 'npm test', file_extensions: ['ts'], timeout_secs: 90 }], suggested: [] };
  });
  await settings.getByRole('button', { name: 'Remove tests', exact: true }).click();
  await settings.getByRole('button', { name: 'Remove tests', exact: true }).waitFor({ state: 'detached' });
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await settings.getByRole('button', { name: 'Remove tests', exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => window.__projectChecks.calls.map(c => [c.method, c.params])), [
    ['remove_check', { name: 'tests', confirm: true }],
    ['add_check', { name: 'tests', command: 'npm test', file_extensions: ['ts'], timeout_secs: 90, confirm: true }],
  ]);
});

test(`${browserName}: Undo cannot restore a removed check into another project`, async t => {
  const { page, settings } = await settingsPage(t, 'checks', () => {
    window.__projectChecks = { calls: [], configured: [{ name: 'tests', command: 'npm test' }], suggested: [] };
  });
  await settings.getByRole('button', { name: 'Remove tests', exact: true }).click();
  const undo = page.getByRole('button', { name: 'Undo', exact: true });
  await undo.waitFor();
  await page.evaluate(() => window.__preview.patch({ workspace: { ...window.__preview.snap.workspace, root: '/other' } }));
  await undo.click();
  await page.getByText('Another project is open, so the check was not put back.').first().waitFor();
  assert.deepEqual(await page.evaluate(() => window.__projectChecks.calls.map(c => c.method)), ['remove_check']);
});

test(`${browserName}: embedded permission rules and extra folders recover independently`, async t => {
  const { settings } = await settingsPage(t, 'safety', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    let first = true;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'list_permission_rules') return { rules: [] };
      if (cmd === 'engine_call' && args.method === 'list_dirs') {
        if (first) { first = false; throw new Error('Folder list unavailable'); }
        return { root: '/project', dirs: ['/shared'], read_only_dirs: ['/reference'] };
      }
      return invoke(cmd, args);
    };
  });
  const rules = settings.getByText('No rules. Dial asks according to the approval mode in the composer.');
  await rules.waitFor();
  await settings.getByText('Could not load extra folders').waitFor();
  await settings.getByRole('button', { name: 'Try again', exact: true }).click();
  await settings.getByText('/shared', { exact: true }).waitFor();
  await settings.getByText('/reference', { exact: true }).waitFor();
  assert.ok(await rules.isVisible());
});

test(`${browserName}: a taken relay port offers the next one`, async t => {
  const { page, settings } = await settingsPage(t, 'integrations', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.binds = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'relay') return invoke(cmd, args);
      if (args.action !== 'start') return { bind: null };
      window.binds.push(args.bind);
      if (window.binds.length === 1) throw 'Address already in use (os error 48)';
      return { bind: args.bind };
    };
  });
  await settings.getByRole('textbox', { name: 'Relay address' }).fill('127.0.0.1:4100');
  await settings.getByRole('button', { name: 'Start', exact: true }).click();
  await settings.getByRole('button', { name: 'Use port 4101' }).click();
  await settings.getByRole('button', { name: 'Stop', exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => window.binds), ['127.0.0.1:4100', '127.0.0.1:4101']);
});

test(`${browserName}: an empty usage period says so and leads to all time`, async t => {
  const { page, settings } = await settingsPage(t, 'usage', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.ranges = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || args.method !== 'stats') return invoke(cmd, args);
      window.ranges.push(args.params.range);
      return { report: { overall: { requests: 0 }, sessions: { sessions: 0 } } };
    };
  });
  await settings.getByText('No requests recorded in this period.').waitFor();
  const all = settings.getByRole('button', { name: 'Show all time' });
  if (!await all.count()) await settings.getByText('7d', { exact: true }).click();
  await all.click();
  await all.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => window.ranges.at(-1)), '');
});

test(`${browserName}: switching usage ranges only loads history and ignores late replies`, async t => {
  const { page, settings } = await settingsPage(t, 'usage', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.usageCalls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || !['usage', 'get_session_stats', 'stats'].includes(args.method)) return invoke(cmd, args);
      window.usageCalls.push(args.method === 'stats' ? args.params.range : args.method);
      if (args.method === 'usage') return { providers: [] };
      if (args.method === 'get_session_stats') return {};
      if (args.params.range === '1d') return new Promise(resolve => { window.finishDay = resolve; });
      return { report: { overall: { requests: args.params.range === '30d' ? 321 : 0 } } };
    };
  });
  await settings.getByRole('radio', { name: '1d' }).click();
  await page.waitForFunction(() => !!window.finishDay);
  await settings.getByRole('radio', { name: '30d' }).click();
  const latest = settings.getByText('321', { exact: true });
  await latest.waitFor();
  await page.evaluate(async () => {
    window.finishDay({ report: { overall: { requests: 1 } } });
    await new Promise(requestAnimationFrame);
  });
  assert.ok(await latest.isVisible(), 'the 1d response must not replace 30d totals');
  assert.deepEqual(await page.evaluate(() => window.usageCalls), ['usage', 'get_session_stats', '7d', '1d', '30d']);
});

test(`${browserName}: the first Identity is created in place without switching to it`, async t => {
  const { page, settings } = await settingsPage(t, 'identities', () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const list = [];
    window.isTauri = true; // The Identity list is only read inside the app.
    window.identityCalls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd.startsWith('identities_') && cmd !== 'identities_list') window.identityCalls.push(cmd);
      if (cmd === 'identities_list') return structuredClone(list);
      if (cmd !== 'identities_create') return invoke(cmd, args);
      const item = { id: 'reviewer', name: args.name, icon: '◈', fileCount: 0, linkCount: 0, docCount: 0, project: '' };
      list.push(item);
      return { def: { ...item, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' };
    };
  });
  const create = settings.getByRole('button', { name: 'Create Identity' });
  await create.waitFor();
  assert.equal(await create.isDisabled(), true);
  const name = settings.getByRole('textbox', { name: 'Identity name' });
  await name.fill('Reviewer');
  await name.press('Enter');
  await settings.locator('.s-row', { hasText: 'Reviewer' }).first().waitFor();
  assert.deepEqual(await page.evaluate(() => window.identityCalls), ['identities_create']);
});

test(`${browserName}: copying an answer confirms on the button, and a refusal does not`, async t => {
  const page = await preview(t, { state: 'session' });
  await page.evaluate(() => {
    window.copied = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async text => {
      if (window.refuse) throw new Error('denied');
      window.copied.push(text);
    } } });
  });
  const copy = page.getByRole('button', { name: 'Copy answer as Markdown' }).last();
  const status = copy.getByRole('status');
  await page.evaluate(() => { window.refuse = true; });
  await copy.press('Enter');
  await page.getByText('Could not copy to the clipboard').first().waitFor();
  assert.equal(await status.textContent(), '');
  await page.evaluate(() => { window.refuse = false; });
  await copy.press('Enter');
  await page.waitForFunction(() => window.copied.length === 1);
  await copy.locator('[role=status]', { hasText: 'Copied' }).waitFor({ state: 'attached' });
  assert.ok((await page.evaluate(() => window.copied[0])).trim());
});
