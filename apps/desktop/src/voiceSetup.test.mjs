import assert from 'node:assert/strict';
import test from 'node:test';
import { createVoiceReadiness, useVoiceSetup } from './voiceSetup.ts';

const ready = { ready: true, options: [{ id: 'piper:one', label: 'One' }] };

test('ready probes share work per scope and kind and still expose setup choices', async t => {
  t.mock.timers.enable({ apis: ['Date'] });
  const cache = createVoiceReadiness();
  const load = t.mock.fn(async () => ready);
  const check = (scope, target) => cache.request(scope, target, undefined, load);
  await Promise.all([check('/a', 'speaker'), check('/a', 'speaker')]);
  const setup = useVoiceSetup();
  await setup.check('speaker', kind => check('/a', kind), assert.fail, { offerReadyOptions: true });
  assert.deepEqual(setup.prompt.value.options, ready.options);
  assert.equal(load.mock.callCount(), 1);
  for (const [scope, kind] of [['/a', 'microphone'], ['/b', 'speaker'], [1, 'speaker'], [2, 'speaker']]) await check(scope, kind);
  assert.equal(load.mock.callCount(), 5);
  t.mock.timers.tick(31_000);
  await check('/a', 'speaker');
  assert.equal(load.mock.callCount(), 6);
});

test('a dismissed setup cannot resume; another check waits for setup and probes once', async t => {
  const cache = createVoiceReadiness();
  const setup = useVoiceSetup();
  const install = Promise.withResolvers();
  const resume = t.mock.fn();
  const probe = t.mock.fn(async () => ready);
  const apply = t.mock.fn(() => install.promise);
  let onProgress;
  const request = (kind, choice, progress) => {
    if (progress) onProgress = progress;
    return cache.request('/a', kind, choice, choice ? apply : probe);
  };
  await setup.check('speaker', request, resume, { offerReadyOptions: true });
  const pending = setup.apply('piper:one');
  onProgress({ done: 2, total: 5 });
  assert.equal(setup.progress.value.done, 2);
  setup.clear();
  const duplicate = request('speaker', 'piper:one');
  const check = setup.check('speaker', request, resume);
  onProgress({ done: 3, total: 5 });
  assert.equal(setup.progress.value, null);
  assert.equal(probe.mock.callCount(), 1);
  assert.equal(apply.mock.callCount(), 1);
  install.resolve(ready);
  await Promise.all([pending, duplicate, check]);
  assert.equal(probe.mock.callCount(), 2);
  assert.equal(resume.mock.callCount(), 1);
});

test('unready, failed and invalidated in-flight probes cannot replace newer readiness', async () => {
  const cache = createVoiceReadiness();
  const check = load => cache.request('/a', 'speaker', undefined, load);
  await check(async () => ({ ready: false, options: [] }));
  await assert.rejects(check(async () => { throw new Error('offline'); }), /offline/);
  const old = Promise.withResolvers();
  const pending = check(() => old.promise);
  cache.invalidate();
  await check(async () => ready);
  old.resolve({ ready: false, options: [] });
  await pending;
  assert.equal(await check(assert.fail), ready);
});
