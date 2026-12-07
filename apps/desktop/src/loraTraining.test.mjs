import test from 'node:test';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';
import vue from '@vitejs/plugin-vue';
import { createSSRApp, h } from 'vue';
import { renderToString } from 'vue/server-renderer';

test('LoRA opens scoped checkpoint status during a turn, but not while restoring a session', async t => {
  const server = await createServer({ root: fileURLToPath(new URL('../', import.meta.url)), configFile: false, plugins: [vue()], server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { default: Page } = await server.ssrLoadModule('/src/components/LoraTraining.vue');
  const calls = [];
  const previous = globalThis.window;
  globalThis.window = { __TAURI_INTERNALS__: { async invoke(command, args) {
    calls.push([command, args]);
    return { format: 'mlx', job: null };
  } } };
  t.after(() => { if (previous === undefined) delete globalThis.window; else globalThis.window = previous; });

  const snap = {
    workspace: { root: '/project' }, sessionId: 'training-chat', engineId: 42,
    connection: { state: 'live' }, turnRunning: true, historyLoading: false,
    model: { provider: 'mlx', modelId: 'local/base' },
  };
  const render = (props) => renderToString(createSSRApp({ render: () => h(Page, { snap: props }) }));
  const html = await render(snap);
  assert.deepEqual(calls.splice(0), [['engine_call', {
    workspaceRoot: '/project', method: 'training_status', params: { model: 'local/base' },
    expectSession: { sessionId: 'training-chat', engineId: 42 },
  }]]);
  const browse = /<button([^>]*)>Browse folder…<\/button>/;
  assert.doesNotMatch(html.match(browse)[1], /\bdisabled\b/);
  assert.match(html, /<button[^>]+disabled[^>]*>Start training…<\/button>/);

  for (const unavailable of [{ historyLoading: true }, { connection: { state: 'starting' } }]) {
    assert.match((await render({ ...snap, ...unavailable })).match(browse)[1], /\bdisabled\b/);
    assert.deepEqual(calls, []);
  }
});
