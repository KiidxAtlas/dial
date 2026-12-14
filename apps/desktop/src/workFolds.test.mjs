import assert from 'node:assert/strict';
import test from 'node:test';
import { workFolds, workLabel } from './workFolds.ts';

const user = (text = 'go') => ({ kind: 'user', text, images: 0 });
const tool = key => ({ kind: 'tool', key, label: 'Read', target: key });
const note = text => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false });
const notice = (message, extra = {}) => ({ kind: 'notice', message, lane: null, noticeKind: null, ...extra });

test('Omni decisions stay visible outside collapsed work', () => {
  const entries = [user(), notice('Omni · Retrieval: focused search', { noticeKind: 'omni', lane: 'divider' }), tool('a'), note('Done.')];
  assert.deepEqual(workFolds(entries, new Set([3]), false, []).get(2).rows, [2]);
});

test("a finished turn's work folds above its answer; notes to Dial, alerts and errors stay in view", () => {
  const entries = [user(), tool('a'), note('checking'), notice('Context compacted'), notice('steer', { noticeKind: 'steer' }), tool('b'), { kind: 'error', message: 'x' }, tool('c'), note('Done.'), user('next'), note('Plain answer.')];
  const folds = workFolds(entries, new Set([8, 10]), false, [{ start: 1, end: 3 }]);
  assert.deepEqual([...folds.keys()], [1]);
  assert.deepEqual(folds.get(1), { user: 0, start: 1, end: 7, rows: [1, 2, 3, 5, 7], tools: 3, running: false });
  assert.equal(workLabel(folds.get(1), 12.4), 'Worked for 12s · 3 tool calls');
  assert.equal(workLabel(folds.get(1), undefined), 'Worked · 3 tool calls');
});

test('a turn that ended without an answer still folds its work; an answer with no work has none', () => {
  const folds = workFolds([user(), tool('a'), { kind: 'error', message: 'failed' }, user(), note('Hi')], new Set([4]), false, []);
  assert.deepEqual([...folds.values()].map(f => f.rows), [[1]]);
});

test('while running, the latest run and the answer being written stay in view', () => {
  const entries = [user(), tool('a'), note('reading'), tool('b'), tool('c'), { ...note('Writ'), streaming: true }];
  const folds = workFolds(entries, new Set(), true, [{ start: 3, end: 4 }]);
  assert.deepEqual(folds.get(1), { user: 0, start: 1, end: 2, rows: [1, 2], tools: 1, running: true });
  assert.equal(workLabel(folds.get(1), 65), 'Working for 1m 5s · 1 tool call');
  assert.equal(workFolds([user(), tool('a')], new Set(), true, []).size, 0, 'the only call stays visible');
});
