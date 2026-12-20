import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const action = (id, onLoad, everyMinutes) => ({ id, revision: id, name: id, prompt: id, onLoad, everyMinutes });

test('Identity action timing combines load and interval without replaying missed ticks or edits', async (t) => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { ActionTiming } = await vite.ssrLoadModule('/src/identityActions.ts');
  const m = 60_000;
  const manual = action('manual', false, null);
  const load = action('load', true, null);
  const both = action('both', true, 2);
  const interval = action('interval', false, 5);
  const scripts = [manual, load, both, interval];
  const timing = new ActionTiming();
  timing.sync(scripts, 0);
  assert.equal(timing.needsClock(scripts), true);
  assert.deepEqual(timing.take(scripts, 0), { action: load, scheduled: false });
  assert.deepEqual(timing.take(scripts, 0), { action: both, scheduled: false });
  assert.equal(timing.take(scripts, 2 * m - 1), undefined);
  assert.deepEqual(timing.take(scripts, 2 * m), { action: both, scheduled: false });
  assert.deepEqual(timing.take(scripts, 20 * m), { action: both, scheduled: false });
  assert.deepEqual(timing.take(scripts, 20 * m), { action: interval, scheduled: false });
  assert.equal(timing.take(scripts, 20 * m), undefined);

  const edited = { ...both, revision: 'edited', everyMinutes: 1 };
  const changed = [manual, edited];
  timing.sync(changed, 20 * m);
  assert.equal(timing.take(changed, 20 * m), undefined);
  assert.deepEqual(timing.take(changed, 21 * m), { action: edited, scheduled: false });
  timing.sync([manual], 21 * m);
  assert.equal(timing.needsClock([manual]), false);
  assert.equal(timing.take([manual], 100 * m), undefined);

  const dated = { ...load, scheduledAt: 60_000 };
  const once = new ActionTiming();
  once.sync([dated], 0);
  assert.deepEqual(once.take([dated], 0), { action: dated, scheduled: false });
  assert.equal(once.needsClock([dated]), true);
  assert.equal(once.take([dated], 59_999), undefined);
  assert.deepEqual(once.take([dated], 60_000), { action: dated, scheduled: true });
  once.sync([dated], 70_000);
  assert.equal(once.needsClock([dated]), false);
  assert.equal(once.take([dated], 70_000), undefined);
  const consumed = { ...dated, onLoad: false, scheduledAt: null };
  const reopened = new ActionTiming();
  reopened.sync([consumed], 80_000);
  assert.equal(reopened.take([consumed], 80_000), undefined);
  const overdue = { ...interval, everyMinutes: null, scheduledAt: 50_000 };
  reopened.sync([overdue], 80_000);
  assert.deepEqual(reopened.take([overdue], 80_000), { action: overdue, scheduled: true });
  assert.equal(reopened.needsClock([overdue]), false);
});
