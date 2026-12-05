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
