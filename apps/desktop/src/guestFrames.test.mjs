import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { effectScope, ref, shallowRef, nextTick } from 'vue';

test('inactive and hidden guests defer pulls and drawing, resuming from the last drawn frame', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { useGuestFrames } = await vite.ssrLoadModule('/src/guestFrames.ts');
  const { appRunnerApi } = await vite.ssrLoadModule('/src/appRunner.ts');
  globalThis.document = Object.assign(new EventTarget(), { hidden: false });
  globalThis.ImageData = class { constructor(width, height) { Object.assign(this, { width, height }); } };
  const scope = effectScope();
  t.after(() => { scope.stop(); delete globalThis.document; delete globalThis.ImageData; });
  const active = ref(false), frame = shallowRef(null), requests = [];
  const paint = t.mock.fn();
  t.mock.method(appRunnerApi, 'frameBytes', (_id, _root, since) => new Promise(resolve => {
    requests.push({ since, reply: seq => resolve(new Uint32Array([seq, 0, 1, 1, 0, 1]).buffer) });
  }));
  const { want } = scope.run(() => useGuestFrames({
    active: () => active.value, root: () => '/', scope: () => 1, frame,
    run: shallowRef({ runId: 'guest' }), live: ref(true), onFailure: assert.fail,
    canvas: shallowRef({ getContext: () => ({ putImageData: paint }) }),
  }));
  want(1);
  assert.equal(requests.length, 0);
  active.value = true;
  await nextTick();
  requests[0].reply(1);
  await nextTick();
  assert.equal(frame.value.seq, 1);
  want(2);
  document.hidden = true;
  document.dispatchEvent(new Event('visibilitychange'));
  requests[1].reply(2);
  want(5);
  want(3);
  await nextTick();
  assert.equal(paint.mock.callCount(), 1);
  assert.equal(requests.length, 2);
  assert.equal(frame.value.seq, 1);
  document.hidden = false;
  document.dispatchEvent(new Event('visibilitychange'));
  await nextTick();
  assert.equal(requests[2].since, 1);
  requests[2].reply(4);
  await nextTick();
  assert.equal(requests[3].since, 4);
  requests[3].reply(5);
  await nextTick();
  assert.equal(frame.value.seq, 5);
  assert.equal(requests.length, 4);
});
