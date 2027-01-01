import assert from 'node:assert/strict';
import test from 'node:test';
import { jobWaitStatus } from './jobWait.ts';

test('a background wait names only the jobs it is for', () => {
  const job = (name, extra) => ({ name, command: 'cargo test', running: true, ...extra });
  const server = job('dev', { command: 'npm run dev', activity: 'building' });
  assert.equal(jobWaitStatus([server], ['bg1']), '');
  assert.equal(jobWaitStatus([server, job('bg1')], ['bg1']), 'running · cargo test');
  assert.equal(jobWaitStatus([job('bg1', { activity: '8 of 12 tests passed', typical_secs: 240 })], ['bg1']),
    '8 of 12 tests passed · usually about 4m · cargo test');
  assert.equal(jobWaitStatus([job('bg1', { command: 'x'.repeat(61) })], ['bg1']), 'running');
  assert.equal(jobWaitStatus([job('bg1'), job('bg2', { activity: 'compiling' })], ['bg1', 'bg2']), '2 commands running · compiling');
  assert.equal(jobWaitStatus([job('bg1', { running: false })], ['bg1']), '');
});
