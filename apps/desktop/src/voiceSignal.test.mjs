import assert from 'node:assert/strict';
import test from 'node:test';
import { effectScope, nextTick, ref } from 'vue';
import { useVoiceSignal, useVoiceWaveform } from './voiceSignal.ts';

function listen(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  const scope = effectScope();
  t.after(() => scope.stop());
  const voice = ref({ phase: 'listening', listening: true, level: 0, queued: [], source: 'USB mic' });
  const signal = scope.run(() => useVoiceSignal(() => voice.value));
  const levels = scope.run(() => useVoiceWaveform(() => voice.value));
  return { ...signal, levels, patch: fields => { Object.assign(voice.value, fields); return nextTick(); } };
}

test('quiet hint follows sustained low input and restarts after microphone recovery', async t => {
  const { source, quiet, patch } = listen(t);
  t.mock.timers.tick(3000);
  await patch({ level: 3 });
  assert.equal(quiet.value, false);
  t.mock.timers.tick(2000);
  assert.equal(quiet.value, true);
  await patch({ source: 'Headset' });
  assert.equal(source.value, 'Headset');
  assert.equal(quiet.value, false);
  t.mock.timers.tick(4000);
  await patch({ level: 45 });
  t.mock.timers.tick(5000);
  assert.equal(quiet.value, false);
  await patch({ level: 0 });
  t.mock.timers.tick(5000);
  assert.equal(quiet.value, true);
  await patch({ listening: false });
  assert.equal(source.value, null);
  assert.equal(quiet.value, false);
});

test('quiet hints require idle foreground capture, and device labels exclude recorder paths', async t => {
  const { source, quiet, patch } = listen(t);
  for (const name of ['/private/bin/recorder', 'C:\\User\\record.exe', undefined]) {
    await patch({ source: name });
    assert.equal(source.value, null);
  }
  for (const state of [{ phase: 'off' }, { phase: 'starting' }, { phase: 'speaking' },
    { phase: 'thinking' }, { listening: false }, { wakeWord: true }, { hearingId: 1 },
    { hearing: true }, { problem: 'Audio unavailable' }, { queued: ['next'] }]) {
    await patch({ phase: 'listening', listening: true, source: 'Mic', wakeWord: false, hearingId: null,
      hearing: false, problem: null, queued: [], ...state });
    t.mock.timers.tick(6000);
    assert.equal(quiet.value, false, JSON.stringify(state));
    if (state.phase === 'off') assert.equal(source.value, null);
  }
});

test('dock samples only live foreground input and discards stale microphone history', async t => {
  const { levels, patch } = listen(t);
  await patch({ level: 37 });
  t.mock.timers.tick(100);
  assert.deepEqual(levels.value, [0, 37]);
  await patch({ level: 0 });
  t.mock.timers.tick(3000);
  assert.deepEqual(levels.value, Array(24).fill(0));
  await patch({ source: 'Headset', level: 12 });
  assert.deepEqual(levels.value, [12]);
  for (const state of [{ phase: 'off', companionWake: 'active' }, { listening: false }, { micPending: 'recovering' }]) {
    await patch(state);
    t.mock.timers.tick(200);
    assert.deepEqual(levels.value, [], JSON.stringify(state));
    await patch({ phase: 'listening', listening: true, micPending: null });
    assert.deepEqual(levels.value, [12]);
  }
});
