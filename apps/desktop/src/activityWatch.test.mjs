import test from 'node:test';
import assert from 'node:assert/strict';
import { canAddress, checkPeerReceipt, checkWorkerReceipt, messageTooLong, resolveRecipient, workerRoster, workerStatus } from './activityWatch.ts';

const worker = { id: 'task-2', watchToken: 'original-engine', name: 'Review', status: 'running', started_ms: 10 };
const session = 'a'.repeat(32), peer = { id: 'b'.repeat(32), summary: 'Review' };

test('worker filters follow reported health and dependencies without treating queued or settled work as live', () => {
  const rows = [worker,
    { ...worker, id: 'task-3', health: 'stalled' },
    { ...worker, id: 'task-4', health: 'slow' },
    { ...worker, id: 'task-5', health: 'stalled', waiting_for_outputs: true },
    { ...worker, id: 'task-6', health: 'slow', status: 'done', result: 'Updated docs' },
    { ...worker, id: 'task-7', status: 'done', collaboration: { stale: ['task-2/plan'] } },
    { ...worker, id: 'task-8', status: 'failed' },
  ];
  const attention = workerRoster(rows, 'Attention', '');
  assert.deepEqual(attention.counts, { All: 7, Running: 1, Attention: 4, Queued: 1, Finished: 1 });
  assert.deepEqual(attention.rows.map(r => r.label), ['stalled', 'slow', 'stale', 'failed']);
  assert.equal(workerRoster(rows, 'Finished', ' DOCS ').rows[0].row.id, 'task-6');
  assert.equal(workerRoster(rows, 'All', 'task-2/plan').rows[0].row.id, 'task-7');
  assert.equal(workerRoster(rows, 'Running', 'docs').rows.length, 0);
});

test('worker rows prioritize the assignment over phase without repeating it for unnamed workers', () => {
  const task = 'Check keyboard navigation';
  for (const [name, title, subtitle] of [['Review', 'Review', task], ['', task, 'editing'], [task, task, 'editing']]) {
    const roster = workerRoster([{ ...worker, name, task, phase: 'editing' }], 'All', worker.id);
    assert.equal(roster.rows[0].title, title);
    assert.equal(roster.rows[0].subtitle, subtitle);
  }
});

test('refresh follows an exact recipient rather than the row position or display name', () => {
  const selected = { kind: 'worker', row: worker };
  const done = { ...worker, status: 'completed' }, other = { ...worker, id: 'task-3' };
  const after = resolveRecipient(selected, [other, done], [peer]);
  assert.deepEqual(after, { kind: 'worker', row: done });
  assert.equal(canAddress(after), false);
  for (const rows of [[], [other], [worker, worker], [{ ...worker, watchToken: 'restarted-engine' }], [{ ...worker, started_ms: 11 }]])
    assert.equal(resolveRecipient(selected, rows, [peer]), null);
  const board = { kind: 'peer', row: peer };
  assert.equal(resolveRecipient(board, [{ ...worker, id: peer.id }], []), null);
  assert.deepEqual(resolveRecipient(board, [], [{ ...peer, id: session }, peer]), board);
});

test('only a single worker, or an exact peer id, can be addressed; cap UTF-8 not JS characters', () => {
  for (const id of ['parent', 'all', 'Review', 'pool-1', 'node:1', 'task-0', 'task-1,task-2'])
    assert.equal(canAddress({ kind: 'worker', row: { ...worker, id } }), false, id);
  assert.equal(canAddress({ kind: 'worker', row: { ...worker, watchToken: '' } }), false);
  assert.equal(canAddress({ kind: 'worker', row: worker }), true);
  assert.equal(canAddress({ kind: 'peer', row: { id: 'short-prefix' } }), false);
  assert.equal(canAddress({ kind: 'peer', row: peer }), true);
  assert.equal(messageTooLong('🖋'.repeat(1024)), false);
  assert.equal(messageTooLong('🖋'.repeat(1024) + 'a'), true);
});

test('draft queues are not message recipients and stale results take precedence over completion', () => {
  assert.equal(workerStatus(worker), 'running');
  const waiting = { ...worker, collaboration: { queued: true, waiting: ['task-1/draft'] } };
  assert.equal(workerStatus(waiting), 'queued');
  assert.equal(canAddress({ kind: 'worker', row: waiting }), false);
  assert.equal(workerStatus({ ...worker, status: 'incomplete', collaboration: { blocked: ['task-1/draft'], stale: ['task-1/draft'] } }), 'blocked');
  assert.equal(workerStatus({ ...worker, status: 'done', collaboration: { stale: ['task-1/draft'] } }), 'stale');
});

test('success requires this recipient’s explicit queued receipt; refusal and ambiguous results are not success', () => {
  const queued = { to: worker.id, status: 'queued' };
  checkWorkerReceipt(worker.id, { receipts: [queued] });
  for (const receipts of [[], [queued, queued], [{ ...queued, to: 'task-3' }], [{ ...queued, status: 'finished' }]])
    assert.throws(() => checkWorkerReceipt(worker.id, { receipts }));
  assert.throws(() => checkWorkerReceipt(worker.id, { receipts: [{ ...queued, status: 'refused', reason: 'Inbox full' }] }), /Inbox full/);
  const receipt = { session_id: session, to: peer.id, queued: true };
  checkPeerReceipt(session, peer.id, receipt);
  for (const reply of [null, { ...receipt, session_id: peer.id }, { ...receipt, to: session }, { ...receipt, queued: false }])
    assert.throws(() => checkPeerReceipt(session, peer.id, reply));
});
