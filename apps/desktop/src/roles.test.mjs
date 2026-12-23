import assert from 'node:assert/strict';
import test from 'node:test';
import { bridgeServer } from '../dev/bridge-fixture.mjs';
import { answerConfirmation } from '../dev/confirmation-fixture.mjs';

function roleSnapshot(root, scope) {
  return { workspace: { root }, connection: { state: 'live', model: 'test', engineVersion: null }, sessions: [], ...scope };
}

function fakeIpc(t, invoke) {
  const previous = globalThis.window;
  t.after(() => { if (previous === undefined) delete globalThis.window; else globalThis.window = previous; });
  globalThis.window = { __TAURI_INTERNALS__: { invoke } };
}

// Exercise Desktop's role catalogs through fake IPC, with no provider probes or downloads.
test('Roles reads embedding and decision choices from the completed shared provider scan', async t => {
  const server = await bridgeServer(t);
  const { loadRoleModels } = await server.ssrLoadModule('/src/roles.ts');
  const talker = { provider: 'local', model_id: 'chat', label: 'Chat', thinking_levels: [], sources: ['listing'] };
  const vectors = { provider: 'local', provider_label: 'Local', model_id: 'vectors', label: 'Vectors', base_url: 'http://localhost:1234/v1' };
  const painter = { ...vectors, model_id: 'artist', label: 'Artist', image_api: null };
  const laya = { ...talker, provider: 'laya', provider_label: 'Laya', model_id: 'decision', label: 'Laya', decision_service: true, enabled: false };
  const root = '/fixture/project';

  for (const [name, reply, expected, error] of [
    ['recognized embedding', () => [vectors], [vectors], null],
    ['older engine sends chat rows', () => [talker], [], /Update the Dial engine/],
    ['embedding listing fails', () => { throw new Error('could not list vectors'); }, [], /could not list vectors/],
  ]) {
    await t.test(name, async s => {
      let scans = 0;
      let scanned = false;
      fakeIpc(s, async (command, args) => {
        assert.equal(args.workspaceRoot, root);
        const { purpose, refresh } = args.params;
        if (args.method === 'image_settings') return { ok: false };
        assert.equal(args.method, 'list_models');
        if (refresh) {
          assert.equal(purpose, undefined);
          assert.equal(args.params.inventory, true);
          scans++;
          await new Promise(resolve => setImmediate(resolve));
          scanned = true;
        }
        if (purpose === 'embedding') {
          assert.equal(scanned, true, 'cached embedding rows must be read after the refresh finishes');
          return { models: reply() };
        }
        if (purpose === 'decision') {
          assert.equal(scanned, true, 'decision rows must be read after the refresh finishes');
          return { models: [laya] };
        }
        return { models: purpose === 'image' ? [painter] : [talker] };
      });
      const models = await loadRoleModels(true, root);
      assert.deepEqual(models.listed, [talker]);
      assert.deepEqual(models.forRole, { embedding: expected, image: [painter] });
      assert.deepEqual(models.decision.rows, [laya]);
      assert.equal(models.decision.error, '');
      assert.match(models.notice, /legacy model choices/);
      if (error) assert.match(models.embeddingError, error);
      else assert.equal(models.embeddingError, '');
      assert.equal(scans, 1);
    });
  }
});

test('one versioned inventory projects independent role states, including blocked routes', async t => {
  const server = await bridgeServer(t);
  const { loadRoleModels, assignListedRole } = await server.ssrLoadModule('/src/roles.ts');
  const { roleSelectable } = await server.ssrLoadModule('/src/roleInventory.ts');
  const root = '/fixture/project';
  const chat = { provider: 'custom', model_id: 'hybrid', label: 'Hybrid', role_readiness: {
    chat: { state: 'ready' }, decision: { state: 'unverified' },
  } };
  const local = { provider: 'mlx', model_id: 'cached.gguf', label: 'Local', role_readiness: {
    embedding: { state: 'needs_setup' },
  } };
  const calls = [];
  fakeIpc(t, async (command, args) => {
    assert.equal(command, 'engine_call');
    calls.push(args);
    return { inventory_version: 1, models: [chat, local] };
  });
  const result = await loadRoleModels(true, root);
  assert.deepEqual(calls, [{ method: 'list_models', workspaceRoot: root, params: { inventory: true, refresh: true } }]);
  assert.deepEqual(result.listed, [chat]);
  assert.deepEqual(result.decision.rows, [chat]);
  assert.deepEqual(result.forRole, { embedding: [local], image: [] });
  assert.equal(result.notice, '');
  assert.equal(roleSelectable(chat, 'chat'), true);
  assert.equal(roleSelectable(chat, 'decision'), true);
  assert.equal(roleSelectable(chat, 'embedding'), false);
  const scoped = { ...chat, role_selectable: { chat: false, decision: true } };
  assert.equal(roleSelectable(scoped, 'chat'), false);
  assert.equal(roleSelectable(scoped, 'decision'), true);
  assert.equal(roleSelectable(scoped, 'image'), false);
  assert.equal(await assignListedRole('embedding', local, root), false);
  assert.equal(calls.length, 1);
});

test('role pickers offer only compatible models reachable on configured providers or downloaded', async t => {
  const server = await bridgeServer(t);
  const { roleOffered } = await server.ssrLoadModule('/src/roleInventory.ts');
  const unverified = { state: 'unverified' };
  const row = (overrides) => ({ provider: 'p', model_id: 'm', label: 'M', sources: ['listing'], kind: 'unknown', ...overrides });
  // Compatible and listed by a provider: offered even before verification.
  assert.equal(roleOffered(row({ role_readiness: { chat: unverified } }), 'chat'), true);
  assert.equal(roleOffered(row({ sources: ['local'], role_readiness: { chat: unverified } }), 'chat'), true);
  // Catalog models of a configured provider are usable; routes needing setup are not choices.
  assert.equal(roleOffered(row({ sources: ['catalog'], role_readiness: { chat: unverified } }), 'chat'), true);
  assert.equal(roleOffered(row({ role_readiness: { chat: { state: 'needs_setup' } } }), 'chat'), false);
  assert.equal(roleOffered(row({ role_readiness: {} }), 'chat'), false);
  // Unknown-kind chat rows are not offered as embedding or image models.
  assert.equal(roleOffered(row({ role_readiness: { embedding: unverified } }), 'embedding'), false);
  assert.equal(roleOffered(row({ current: true, role_readiness: { embedding: unverified } }), 'embedding'), true);
  assert.equal(roleOffered(row({ kind: 'embedding', sources: ['installed'], role_readiness: { embedding: unverified } }), 'embedding'), true);
  assert.equal(roleOffered(row({ role_readiness: { image: unverified } }), 'image'), false);
  assert.equal(roleOffered(row({ image_api: 'images', role_readiness: { image: unverified } }), 'image'), true);
  assert.equal(roleOffered(row({ sources: ['catalog'], image_output: true, role_readiness: { image: unverified } }), 'image'), true);
  assert.equal(roleOffered(row({ image_capability: 'candidate', role_readiness: { image: unverified } }), 'image'), true);
  assert.equal(roleOffered(row({ image_output: true, image_api: 'disabled', role_readiness: { image: unverified } }), 'image'), false);
  assert.equal(roleOffered(row({ kind: 'image', sources: ['local'], role_readiness: { image: { state: 'unverified', reason_code: 'checkpoint_unavailable' } } }), 'image'), false);
  // A verified route is always offered.
  assert.equal(roleOffered(row({ sources: ['catalog'], role_readiness: { embedding: { state: 'ready' } } }), 'embedding'), true);
});

test('image candidates save directly without a verification request or a fabricated ready state', async t => {
  const server = await bridgeServer(t);
  const { assignListedRole } = await server.ssrLoadModule('/src/roles.ts');
  const { libraryRoleOffered, roleSelectable } = await server.ssrLoadModule('/src/roleInventory.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const root = '/fixture/project';
  const scope = { sessionId: 'original', engineId: 17 };
  snapshot.value = roleSnapshot(root, scope);
  t.after(() => { snapshot.value = null; });
  const calls = [];
  fakeIpc(t, async (command, args) => {
    if (command === 'engine_call') calls.push(args);
    if (args.method === 'set_role_model') snapshot.value = { ...snapshot.value };
  });
  const row = { provider: 'served', model_id: 'artist', label: 'Artist', sources: ['catalog'], enabled: false,
    role_readiness: { image: { state: 'unverified', reason_code: 'image_probe_required' } } };
  assert.equal(roleSelectable(row, 'image'), true);
  assert.equal(libraryRoleOffered(row, 'image'), true);
  assert.equal(await assignListedRole('image', row, root), true);
  assert.deepEqual(calls, [{ workspaceRoot: root, expectSession: scope, method: 'set_role_model',
    params: { role: 'image', provider: 'served', model_id: 'artist', thinking: null, inventory: true } }]);
  assert.equal(row.role_readiness.image.state, 'unverified');
  for (const image of [{ state: 'needs_setup' }, { state: 'unverified', reason_code: 'image_output_route_missing' }]) {
    assert.equal(roleSelectable({ ...row, current: true, role_readiness: { image } }, 'image'), false);
  }
});

test('listed roles save the exact route without probing or rediscovering providers', async t => {
  const server = await bridgeServer(t);
  const { assignListedRole, assignDecisionModel, assignChatRole } = await server.ssrLoadModule('/src/roles.ts');
  const { roleSelectable, roleOptionLabel } = await server.ssrLoadModule('/src/roleInventory.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const root = '/fixture/project';
  const scope = { sessionId: 'original', engineId: 17 };
  snapshot.value = roleSnapshot(root, scope);
  t.after(() => { snapshot.value = null; });
  const calls = [];
  fakeIpc(t, async (command, args) => { calls.push([command, args]); });
  for (const [role, purpose, save] of [
    ['embedding', 'embedding', row => assignListedRole('embedding', row, root)],
    ['decision', 'decision', row => assignDecisionModel(row, null, root)],
    ['small', 'chat', row => assignChatRole('small', row, null, root)],
  ]) {
    const row = { provider: 'served', model_id: 'shared', route_id: 'exact', kind: purpose,
      role_readiness: { [purpose]: { state: 'unverified' } } };
    assert.equal(roleOptionLabel(row, purpose, 'Shared'), 'Shared');
    assert.equal(await save(row), true);
    assert.deepEqual(calls.splice(0), [
      ['engine_call', { workspaceRoot: root, expectSession: scope, method: 'set_role_model',
        params: { role, provider: 'served', model_id: 'shared', thinking: null, inventory: true, route_id: 'exact' } }],
      ['apply_saved_settings', { workspaceRoot: root, expectSession: scope }],
    ]);
    assert.equal(row.role_readiness[purpose].state, 'unverified');
    row.role_readiness[purpose].reason_code = 'checkpoint_unavailable';
    assert.equal(roleSelectable(row, purpose), false);
  }
});

test('selecting a served embedding sends only its identity and scopes reload to the original session', async t => {
  const server = await bridgeServer(t);
  const { assignListedRole } = await server.ssrLoadModule('/src/roles.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const root = '/fixture/project';
  const scope = { sessionId: 'original', engineId: 17 };
  const row = { provider: 'lmstudio', model_id: 'vectors', base_url: 'http://localhost:1234/v1' };

  t.after(() => { snapshot.value = null; });
  for (const [name, fail] of [['session switched after save', false], ['stale catalog', true], ['older engine', true]]) await t.test(name, async s => {
    const calls = [];
    snapshot.value = roleSnapshot(root, scope);
    fakeIpc(s, async (method, args) => {
      calls.push([method, args]);
      if (name === 'stale catalog') throw new Error('Not a selectable role model');
      if (name === 'older engine') throw new Error('unknown RPC method set_role_model');
      if (method === 'engine_call') snapshot.value = { ...snapshot.value, sessionId: 'another', engineId: 18 };
      if (method === 'apply_saved_settings' && args.expectSession.engineId !== snapshot.value.engineId) throw new Error('The active session changed');
    });
    assert.equal(await assignListedRole('embedding', row, root), !fail);
    assert.deepEqual(calls, [
      ['engine_call', { workspaceRoot: root, expectSession: scope, method: 'set_role_model', params: {
        role: 'embedding', provider: 'lmstudio', model_id: 'vectors', thinking: null,
      } }],
      ...(!fail ? [['apply_saved_settings', { workspaceRoot: root, expectSession: scope }]] : []),
    ]);
  });
});

test('Unassigned clears the effective scope only and reloads the originating session', async t => {
  const server = await bridgeServer(t);
  const { unassignRole } = await server.ssrLoadModule('/src/roles.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const root = '/fixture/project';
  const session = { sessionId: 'original', engineId: 17 };
  const key = 'model_roles.embedding';
  t.after(() => { snapshot.value = null; });

  for (const [name, scope, accept, removed, saved] of [
    ['global assignment', 'global', false, true, true],
    ['project override over a global role', 'project', true, false, true],
    ['cancelled project clear', 'project', false, false, false],
    ['already changed global assignment', 'global', false, false, false],
    ['older engine without scope', undefined, true, false, true],
    ['cancelled clear on an older engine', undefined, false, false, false],
  ]) await t.test(name, async s => {
    const calls = [];
    snapshot.value = roleSnapshot(root, session);
    await answerConfirmation(s, server, () => { calls.push(['confirm']); return accept; });
    fakeIpc(s, async (command, args) => {
      assert.equal(args.workspaceRoot, root);
      assert.deepEqual(args.expectSession, session);
      if (command === 'apply_saved_settings') {
        calls.push(['apply']);
        return true;
      }
      assert.equal(command, 'engine_call');
      calls.push([args.method, args.params]);
      if (args.method === 'get_settings') return { scope };
      if (args.method === 'reset_setting') return { removed };
      if (args.method === 'set_setting') return { saved: true };
      assert.fail(`unexpected RPC ${args.method}`);
    });
    assert.equal(await unassignRole('embedding', root), saved);
    assert.deepEqual(calls, [
      ['get_settings', { key }],
      ...(scope !== 'global' ? [['confirm']] : []),
      ...(scope !== 'global' && accept ? [['set_setting', { key, scope: 'project', value: { provider: 'inherit', model: '' } }]] : []),
      ...(scope === 'global' ? [['reset_setting', { key, scope }]] : []),
      ...(saved ? [['apply']] : []),
    ]);
  });
});

test('older decision listings mark the configured chat fallback without adopting special services', async t => {
  const server = await bridgeServer(t);
  const { listDecisionModels } = await server.ssrLoadModule('/src/roles.ts');
  const root = '/fixture/project';
  const chat = { provider: 'local', model_id: 'chat', label: 'Chat', thinking_levels: [], sources: ['listing'], current: false };
  const legacy = [
    chat,
    { ...chat, provider: 'laya', model_id: 'decision', current: true },
    { ...chat, provider: 'omni', model_id: 'd1-omni-2b' },
  ];

  for (const scenario of ['ignored purpose', 'rejected purpose', 'scan failed']) await t.test(scenario, async s => {
    const calls = [];
    fakeIpc(s, async (command, args) => {
      assert.equal(command, 'engine_call');
      assert.equal(args.workspaceRoot, root);
      calls.push([args.method, args.params]);
      if (args.method === 'get_settings') return { settings: [
        { key: 'model_roles.decision.provider', value: 'local' },
        { key: 'model_roles.decision.model', value: 'chat' },
      ] };
      if (args.params.purpose === 'decision') {
        if (scenario === 'scan failed') throw new Error('scan failed');
        if (scenario === 'rejected purpose') throw new Error('invalid_params: purpose must be "chat", "image" or "embedding"');
      }
      return { models: legacy };
    });
    if (scenario === 'scan failed') await assert.rejects(listDecisionModels(true, root), /scan failed/);
    else {
      const { rows, notice } = await listDecisionModels(true, root);
      assert.deepEqual(rows, [{ ...chat, current: true }]);
      assert.match(notice, /Update the Dial engine/);
    }
    assert.deepEqual(calls.filter(([method, params]) => method === 'list_models' && params.refresh), [
      ['list_models', { inventory: true, purpose: 'decision', refresh: true }],
      ...(scenario === 'rejected purpose' ? [['list_models', { purpose: 'decision', refresh: true }], ['list_models', { refresh: true }]] : []),
    ]);
  });
});

test('Omni can be assigned before startup without bypassing route eligibility', async t => {
  const server = await bridgeServer(t);
  const { assignDecisionModel } = await server.ssrLoadModule('/src/roles.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const root = '/fixture/project';
  const row = { provider: 'omni', model_id: 'd1-omni-2b', decision_service: true,
    role_readiness: { decision: { state: 'unverified', reason_code: 'decision_probe_required' } } };
  const writes = [];
  fakeIpc(t, async (command, args) => {
    if (command === 'engine_call') writes.push(args.params);
    if (command === 'apply_saved_settings') { snapshot.value = null; return true; }
  });
  for (const [extra, expected] of [
    [{}, {}],
    [{ role_selectable: { decision: true } }, { inventory: true }],
    [{ route_id: 'local' }, { inventory: true, route_id: 'local' }],
    [{ role_selectable: { decision: false } }, null],
  ]) {
    snapshot.value = roleSnapshot(root, { sessionId: 'chat', engineId: 17 });
    assert.equal(await assignDecisionModel({ ...row, ...extra }, null, root), !!expected);
    assert.deepEqual(writes.splice(0), expected ? [{ role: 'decision', provider: 'omni', model_id: row.model_id, thinking: null, ...expected }] : []);
  }
  snapshot.value = null;
});

test('decision assignment sends a thinking level only for a chat model', async t => {
  const server = await bridgeServer(t);
  const { assignDecisionModel } = await server.ssrLoadModule('/src/roles.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const root = '/fixture/project';
  const scope = { sessionId: 'original', engineId: 17 };
  for (const [provider, model, service, enabled, thinking] of [
    ['omni', 'd1-omni-2b', true, false, null],
    ['omni', 'd1-omni-2b', true, true, null],
    ['local', 'chat', false, true, 'low'],
  ]) await t.test(`${provider}, enabled=${enabled}`, async s => {
    const calls = [];
    snapshot.value = roleSnapshot(root, scope);
    fakeIpc(s, async (command, args) => {
      calls.push([command, args]);
      if (command === 'apply_saved_settings') { snapshot.value = null; return true; }
    });
    const row = { provider, model_id: model, decision_service: service, enabled };
    assert.equal(await assignDecisionModel(row, 'low', root), enabled);
    assert.deepEqual(calls, enabled ? [
      ['engine_call', { workspaceRoot: root, expectSession: scope, method: 'set_role_model', params: {
        role: 'decision', provider, model_id: model, thinking,
      } }],
      ['apply_saved_settings', { workspaceRoot: root, expectSession: scope }],
    ] : []);
  });
  snapshot.value = null;
});


test('model pickers distinguish missing, unverified and confirmed role evidence', async t => {
  const server = await bridgeServer(t);
  const { pickerReadinessLabel } = await server.ssrLoadModule('/src/roleInventory.ts');
  assert.equal(pickerReadinessLabel(), '');
  for (const [state, label] of [['unverified', 'Unverified'], ['needs_setup', 'Needs setup'], ['ready', 'Ready']]) {
    assert.equal(pickerReadinessLabel({ state }), label);
  }
});
