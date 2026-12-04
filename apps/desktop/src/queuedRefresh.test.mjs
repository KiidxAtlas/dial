import test from 'node:test';
import assert from 'node:assert/strict';
import { queuedRefresh } from './queuedRefresh.ts';

test('refresh does not overlap and the latest invalidation still runs', async () => {
  const queue = queuedRefresh();
  const calls = [];
  const read = Promise.withResolvers();
  const started = Promise.withResolvers();
  const first = queue(async () => {
    calls.push('first');
    started.resolve();
    await read.promise;
  });
  await started.promise;
  queue(async () => { calls.push('superseded'); });
  const last = queue(async () => { calls.push('latest'); });
  assert.deepEqual(calls, ['first']);
  read.resolve();
  await Promise.all([first, last]);
  assert.deepEqual(calls, ['first', 'latest']);
  await queue(async () => { calls.push('next'); });
  assert.deepEqual(calls, ['first', 'latest', 'next']);
});
