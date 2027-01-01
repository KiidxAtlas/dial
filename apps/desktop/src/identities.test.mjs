import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const root = '/project';
const key = (chat) => `${root}\0${chat}`;

async function loadIdentities(t, persisted) {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const model = await vite.ssrLoadModule('/src/identities.ts');
  const previous = globalThis.window;
  const wasTauri = globalThis.isTauri;
  globalThis.isTauri = true;
  t.after(() => {
    if (previous === undefined) delete globalThis.window; else globalThis.window = previous;
    if (wasTauri === undefined) delete globalThis.isTauri; else globalThis.isTauri = wasTauri;
  });
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (command, args) => {
        if (command === 'identities_preferences') return { agentLocked: true, selections: structuredClone(persisted) };
        assert.equal(command, 'identities_select');
        const target = `${args.root}\0${args.session}`;
        if (!args.draft || !Object.hasOwn(persisted, target)) persisted[target] = { id: args.id, changedByAgent: false };
      },
    },
  };
  await model.refreshIdentityPreferences();
  return model;
}

test('Identity selections are chat-specific and restore from native preferences on restart', async (t) => {
  const saved = {};
  await t.test('select in A, open a fresh B, and choose Default Dial in B', async (t) => {
    const model = await loadIdentities(t, saved);
    await model.setActiveIdentity('reviewer', root, 'A');
    assert.equal(model.activeIdentityId(root, 'A'), 'reviewer');
    assert.equal(model.activeIdentityId(root, null), null);
    assert.equal(model.activeIdentityId(root, 'B'), null);
    await model.setActiveIdentity('writer', root, 'B');
    assert.equal(model.activeIdentityId(root, 'A'), 'reviewer');
    assert.equal(model.activeIdentityId(root, 'B'), 'writer');
    await model.setActiveIdentity(null, root, 'B');
    assert.deepEqual(saved[key('B')], { id: null, changedByAgent: false });
  });
  await t.test('restart with a fresh frontend module', async (t) => {
    const model = await loadIdentities(t, saved);
    assert.equal(model.activeIdentityId(root, 'A'), 'reviewer');
    assert.equal(model.activeIdentityId(root, 'B'), null);
    assert.equal(model.activeIdentityId(root, null), null);
    assert.equal(model.activeIdentityId('/another-project', 'A'), null);
  });
});

test('a draft choice hands off only to its fresh chat, never to an existing selection', async (t) => {
  const saved = { [key('A')]: { id: null, changedByAgent: true } };
  const model = await loadIdentities(t, saved);
  await model.setActiveIdentity('reviewer', root, null);
  model.syncSessionIdentity(root, 'A', root, null, false);
  await model.settleIdentitySelection();
  assert.equal(model.activeIdentityId(root, 'A'), null);
  assert.equal(model.activeIdentityId(root, null), 'reviewer');
  assert.equal(model.identitySwitchedByAgent(root, 'A'), true);
  model.syncSessionIdentity(root, 'B', root, null, true);
  await model.settleIdentitySelection();
  assert.deepEqual(saved[key('B')], { id: 'reviewer', changedByAgent: false });
  assert.equal(model.activeIdentityId(root, 'B'), 'reviewer');
  assert.equal(model.activeIdentityId(root, null), null);
});

test('Identity resource refresh merges untouched fields and respects typing during save', async (t) => {
  const { shallowRef, nextTick, effectScope } = await import('vue');
  const { useResourceDrafts } = await loadIdentities(t, {});
  const id = shallowRef('reviewer');
  const rows = shallowRef([{ id: 'a', title: 'Example', content: 'Original' }, { id: 'b', title: '', content: '' }]);
  const scope = effectScope();
  t.after(() => scope.stop());
  const { drafts, save } = scope.run(() => useResourceDrafts(() => id.value, () => rows.value, ['title', 'content']));
  drafts.a.title = ' Local ';
  rows.value = [{ id: 'a', title: 'Remote', content: 'Updated' }];
  await nextTick();
  assert.deepEqual(drafts, { a: { title: ' Local ', content: 'Updated' } });
  const pending = save('a', async values => ({ ...values, title: values.title.trim() }));
  drafts.a.content = 'Still typing';
  await pending;
  assert.deepEqual(drafts.a, { title: 'Local', content: 'Still typing' });
  id.value = 'writer';
  await nextTick();
  assert.deepEqual(drafts.a, { title: 'Remote', content: 'Updated' });
});

test('Identity imports reject oversized drops before reading and continue after failures', async (t) => {
  const { identityApi, importIdentityResources } = await loadIdentities(t, {});
  const attached = [];
  let refreshes = 0;
  identityApi.list = async () => { refreshes++; return []; };
  identityApi.addFile = async (id, path) => {
    if (path === '/missing.pdf') throw new Error('Not found');
    attached.push([id, path]);
  };
  const message = await importIdentityResources('reviewer', [
    '/first.pdf', { name: 'huge.pdf', size: 64 * 1024 * 1024 + 1 }, '/missing.pdf', '/last.pdf',
  ], 'file');
  assert.match(message, /huge.pdf: .*64 MiB/);
  assert.match(message, /missing.pdf: .*Not found/);
  assert.deepEqual(attached, [['reviewer', '/first.pdf'], ['reviewer', '/last.pdf']]);
  assert.equal(refreshes, 1);
});

test('importIdentity refreshes the list only when an archive is imported', async (t) => {
  const { identities, identityApi, importIdentity } = await loadIdentities(t, {});
  const importedSummary = {
    id: 'shared-reviewer',
    name: 'Shared Reviewer',
    description: '',
    icon: '◈',
    accent: '',
    updated: 1,
    changedByAgent: false,
    hasAgentsMd: true,
    fileCount: 1,
    linkCount: 0,
    docCount: 0,
    project: '',
  };
  let refreshes = 0;
  let calls = 0;
  identityApi.list = async () => { refreshes++; return [importedSummary]; };
  identityApi.import = async () => {
    calls++;
    if (calls === 1) return null;
    return { def: { ...importedSummary, version: 1, created: 1, files: [], links: [], docs: [], actions: [] }, agentsMd: 'Be thorough.', links: [], docs: [], resourcesDir: '' };
  };
  assert.equal(await importIdentity(), null);
  assert.equal(refreshes, 0);
  const full = await importIdentity();
  assert.equal(full?.def.id, 'shared-reviewer');
  assert.equal(refreshes, 1);
  assert.deepEqual(identities.list.map((item) => item.id), ['shared-reviewer']);
});
