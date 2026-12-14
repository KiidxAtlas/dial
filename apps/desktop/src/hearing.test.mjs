import test from 'node:test';
import assert from 'node:assert/strict';
import { hearingExamples, hearingRoute } from './hearing.ts';

const replay = { enabled: true, recording: true, frames: 1, audio: true, audio_secs: 5 };

test('Hearing examples require usable history and follow each source independently', () => {
  for (const [changes, count] of [
    [{ enabled: false }, 0], [{ capture_paused: true }, 0], [{ recording: false }, 0], [{ audio: false }, 0], [{ audio_secs: 0 }, 0],
    [{ audio_error: 'denied' }, 0], [{ audio_error: 'denied', microphone: true, microphone_secs: 1 }, 3],
    [{ audio: false, microphone: true, microphone_secs: 1, microphone_error: 'denied' }, 0],
    [{ frames: 0 }, 2], [{ error: 'denied' }, 2], [{}, 3],
  ]) assert.equal(hearingExamples({ ...replay, ...changes }).length, count, JSON.stringify(changes));
});

test('native audio takes precedence over a local fallback and missing route data stays unknown', () => {
  const main = { label: 'Chat', local: false, acceptsAudio: true };
  const role = { model: 'Listener', local: true };
  assert.deepEqual(hearingRoute(main, role), { model: 'Chat', local: false, main: true });
  assert.equal(hearingRoute(null, role), undefined);
  assert.equal(hearingRoute({ ...main, acceptsAudio: undefined }, role), undefined);
  const text = { ...main, acceptsAudio: false };
  assert.deepEqual(hearingRoute(text, role), { ...role, main: false });
  assert.equal(hearingRoute(text, null), null);
  assert.equal(hearingRoute(text, undefined), undefined);
});
