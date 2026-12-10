import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';

// Loaded through Vite: the backgrounds package resolves like it does in the app.
const server = await createServer({ root: fileURLToPath(new URL('../', import.meta.url)), configFile: false, appType: 'custom', logLevel: 'error', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
const { LiveSignal, stationOf } = await server.ssrLoadModule('/src/liveSignal.ts');
test.after(() => server.close());

const user = { kind: 'user', text: 'go', images: 0 };
const tool = (activity, state = 'running') => ({ kind: 'tool', key: activity + state, label: activity, activity, state, target: '' });
const answer = (text, streaming = true) => ({ kind: 'assistant', text, reasoning: '', streaming, abandoned: false });
const snap = (entries, extra = {}) => ({ sessionId: 's', engineId: 1, turnRunning: true, entries, approvals: [], question: null, ...extra });

test('the station follows what the agent is doing', () => {
  assert.equal(stationOf(null), 'standby');
  assert.equal(stationOf(snap([user], { turnRunning: false })), 'standby');
  assert.equal(stationOf(snap([user])), 'thinking');
  assert.equal(stationOf(snap([user, tool('read')])), 'reading');
  assert.equal(stationOf(snap([user, tool('edit')])), 'editing');
  assert.equal(stationOf(snap([user, tool('verify')])), 'running');
  assert.equal(stationOf(snap([user, tool('webSearch')])), 'browsing');
  assert.equal(stationOf(snap([user, tool('read', 'succeeded')])), 'thinking');
  assert.equal(stationOf(snap([user, answer('')])), 'thinking');
  assert.equal(stationOf(snap([user, answer('Here')])), 'answering');
  assert.equal(stationOf(snap([user, tool('run')], { approvals: [{}] })), 'waiting');
});

test('events show as static, a finished turn as a pulse, a failure as a fault', () => {
  const live = new LiveSignal();
  live.observe(snap([user, tool('read', 'succeeded')], { turnRunning: false }), 0);
  let s = live.sample(0, 'dark');
  assert.equal(s.sinceBurst, Infinity, 'opening a session replays no history');
  assert.equal(s.readout, 'Ready');
  live.observe(snap([user, tool('read', 'succeeded'), user]), 1000);
  live.observe(snap([user, tool('read', 'succeeded'), user, tool('edit')]), 2000);
  s = live.sample(2500, 'dark');
  assert.equal(s.sinceBurst, 0.5);
  assert.equal(s.target, 3);
  assert.match(s.readout, /^00:01 · 1 call$/);
  live.observe(snap([user, tool('read', 'succeeded'), user, tool('edit', 'succeeded'), answer('Done.', false)], { turnRunning: false }), 4000);
  s = live.sample(4200, 'dark');
  assert.ok(Math.abs(s.sinceDone - 0.2) < 1e-9);
  assert.equal(s.readout, 'Last turn 00:03 · 1 call');
  live.observe(snap([user, tool('read', 'succeeded'), user, tool('edit', 'succeeded'), answer('Done.', false), user]), 5000);
  live.observe(snap([user, tool('read', 'succeeded'), user, tool('edit', 'succeeded'), answer('Done.', false), user, { kind: 'error', message: 'x' }], { turnRunning: false }), 6000);
  s = live.sample(6000, 'light', true);
  assert.equal(s.fault, 1);
  assert.equal(s.sinceDone, Infinity, 'a still picture has no transient effects');
  assert.equal(s.readout, 'Turn failed · see the transcript');
});

test('the band eases toward its station', () => {
  const live = new LiveSignal();
  live.observe(snap([user], { turnRunning: false }), 0);
  live.sample(0, 'dark');
  live.observe(snap([user, tool('run')]), 0);
  const mid = live.sample(150, 'dark').station;
  assert.ok(mid > 0 && mid < 4, `station ${mid}`);
  assert.equal(live.sample(150, 'dark', true).station, 4);
});
