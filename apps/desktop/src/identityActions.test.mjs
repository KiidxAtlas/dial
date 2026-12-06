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
  assert.equal(timing.take(scripts, 0), load);
  assert.equal(timing.take(scripts, 0), both);
  assert.equal(timing.take(scripts, 2 * m - 1), undefined);
  assert.equal(timing.take(scripts, 2 * m), both);
  assert.equal(timing.take(scripts, 20 * m), both);
  assert.equal(timing.take(scripts, 20 * m), interval);
  assert.equal(timing.take(scripts, 20 * m), undefined);

  const edited = { ...both, revision: 'edited', everyMinutes: 1 };
  const changed = [manual, edited];
  timing.sync(changed, 20 * m);
  assert.equal(timing.take(changed, 20 * m), undefined);
  assert.equal(timing.take(changed, 21 * m), edited);
  timing.sync([manual], 21 * m);
  assert.equal(timing.take([manual], 100 * m), undefined);
});
