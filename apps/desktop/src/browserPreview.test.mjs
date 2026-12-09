import assert from 'node:assert/strict';
import test from 'node:test';
import { startPreview } from '../dev/preview-backend.js';

function browserTab(t, response) {
  const win = {};
  // Like Tauri's Browser child webview: present but not replaceable or authorized.
  Object.defineProperty(win, '__TAURI_INTERNALS__', { value: Object.freeze({
    metadata: { currentWebview: { label: 'browser-1' } },
    invoke() { assert.fail('preview invoked native IPC'); },
  }) });
  const globals = { window: win, document: {}, location: { search: '?state=question' } };
  for (const [key, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, key, { value, configurable: true });
    t.after(() => { delete globalThis[key]; });
  }
  t.mock.method(globalThis, 'fetch', async path => {
    assert.equal(path, '/.tmp/ui-preview/question.json');
    return response;
  });
  return win;
}

test('preview subscribes and publishes snapshots without replacing the browser tab bridge', async t => {
  const win = browserTab(t, Response.json({ title: 'Fixture', sessions: [] }));
  await startPreview();
  const bridge = win.__dialDevInternals;
  assert.notEqual(bridge, win.__TAURI_INTERNALS__);
  assert.equal((await bridge.invoke('snapshot')).snapshot.title, 'Fixture');
  let title;
  await bridge.invoke('plugin:event|listen', { event: 'snapshot', handler: bridge.transformCallback(e => { title = e.payload.full.title; }) });
  win.__preview.snap = { ...win.__preview.snap, title: 'Updated' };
  assert.equal(title, 'Updated');
});

test('missing fixtures, including an HTML fallback, stop preview startup with recovery instructions', async t => {
  const win = browserTab(t, new Response('<html></html>', { headers: { 'content-type': 'text/html' } }));
  await assert.rejects(startPreview(), /npm run preview:ui -- --fixtures/);
  assert.equal(win.__dialDevInternals, undefined);
});

test('preview session actions reject replaced workers and only act on the original session', async t => {
  const root = '/projects/preview';
  const win = browserTab(t, Response.json({ workspace: { root }, sessionId: 'a', sessions: [], entries: [], turnRunning: false }));
  await startPreview();
  const { invoke } = win.__dialDevInternals;
  const state = win.__preview;
  const scope = { workspaceRoot: root, expectSession: { sessionId: 'a', engineId: state.snap.engineId } };
  const path = `${root}/chat.md`;
  const commands = { send_prompt: { text: 'Hello', images: [], inlineImages: [] }, steer: { text: 'A note' }, undo_turn: {}, export_session: { path }, retry_turn: {}, compact_session: { method: 'handoff' } };
  assert.equal(await invoke('plugin:dialog|save', { options: { title: 'Export session as Markdown', defaultPath: path } }), path);
  assert.equal(state.snap.canSend, true);
  await assert.rejects(invoke('steer', { ...scope, ...commands.steer }), /not running/i);
  assert.deepEqual(await invoke('send_prompt', { ...scope, ...commands.send_prompt }), { displayed: null, identityId: null });
  assert.equal(state.snap.turnRunning, true);
  assert.equal(state.snap.canSend, false);
  assert.deepEqual(state.snap.entries, [{ kind: 'user', text: 'Hello', images: 0 }]);
  await invoke('steer', { ...scope, ...commands.steer });
  assert.equal(state.snap.entries.at(-1).message, 'A note');
  await assert.rejects(invoke('undo_turn', scope), /running/i);
  state.patch({ turnRunning: false });
  assert.equal(state.snap.canSend, true);
  assert.deepEqual(await invoke('compact_session', { ...scope, ...commands.compact_session }), { compacted: false, context_reset: true });
  assert.equal(await invoke('retry_turn', scope), null);
  assert.equal(state.snap.turnRunning, true);
  await invoke('export_session', { ...scope, path });
  assert.equal(state.lastExport.path, path);
  assert.equal(state.lastExport.sessionId, 'a');
  assert.equal(state.snap.turnRunning, true);
  state.patch({ turnRunning: false });
  assert.deepEqual(await invoke('undo_turn', scope), { outcome: 'complete', dropped: 2 });
  assert.deepEqual(state.snap.entries, []);
  state.patch({ engineId: scope.expectSession.engineId + 1 });
  for (const [cmd, args] of Object.entries(commands)) {
    await assert.rejects(invoke(cmd, { ...scope, ...args }), { code: 'scope_changed' });
  }
  assert.deepEqual(state.snap.entries, []);
  assert.equal(state.lastExport.engineId, scope.expectSession.engineId);
});
