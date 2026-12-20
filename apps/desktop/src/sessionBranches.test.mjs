import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

test('branch browsing uses prompt text only as an unambiguous hint and scopes comparison to the requesting engine', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { branchStart, branchPageSize, filterBranches, compareBranch, navigateBranch } = await vite.ssrLoadModule('/src/sessionBranches.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const nodes = Array.from({ length: 10000 }, (_, i) => ({ kind: 'user', text: `prompt ${i}`, current: i === 9999, on_active_branch: true }));
  assert.equal(branchPageSize, 40);
  assert.equal(branchStart(nodes, 'prompt\n 512'), 512);
  nodes[0].text = 'prompt 512';
  assert.equal(branchStart(nodes, 'prompt 512'), 9999);
  nodes[0].on_active_branch = false;
  nodes[0].label = 'ALTERNATIVE';
  assert.equal(branchStart(nodes, 'prompt 512'), 512);
  assert.equal(branchStart(nodes, 'prompt 51…'), 9999);
  assert.deepEqual(filterBranches(nodes, ' alternative '), [nodes[0]]);
  assert.equal(filterBranches(nodes, ''), nodes);

  const owner = { workspace: { root: '/project' }, sessionId: 'S', engineId: 3 };
  snapshot.value = { ...owner, connection: { state: 'live' }, turnRunning: true, canSend: true };
  const previous = globalThis.window;
  t.after(() => { if (previous === undefined) delete globalThis.window; else globalThis.window = previous; });
  let calls = 0;
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls++;
    assert.equal(cmd, 'engine_call');
    assert.equal(args.method, 'session_tree');
    assert.equal(args.workspaceRoot, '/project');
    assert.deepEqual(args.expectSession, { sessionId: 'S', engineId: 3 });
    assert.deepEqual(args.params, { compare_entry_id: 'a' });
    snapshot.value = { ...snapshot.value, engineId: 4 };
    return { session_id: 'S', comparison: { entry_id: 'a' } };
  } } };
  await assert.rejects(navigateBranch(owner, 'a', true), /idle chat/);
  await assert.rejects(compareBranch(owner, 'a'), /chat changed/);
  await assert.rejects(compareBranch(owner, 'a'), /Reopen branches/);
  assert.equal(calls, 1);
});
