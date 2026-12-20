import test from 'node:test';
import assert from 'node:assert/strict';
import { checkpointsFor, compareCheckpoints, reviewedSelection } from './recordedTurns.ts';

test('comparison offers only other retained checkpoints for this exact file in journal order', () => {
  const turns = [7, 6, null, 4, 3].map(turn => ({ turn, files: [turn === 6 ? 'other/a' : 'a'] }));
  assert.deepEqual(checkpointsFor(turns, 'a', 4).map(t => t.turn), [7, 3]);
  assert.deepEqual(checkpointsFor(turns, 'missing'), []);
});

test('multi-file restore needs explicit selection of safe complete previews in one turn', () => {
  const a = { path: 'a', turn: 7, token: 'first', diff: 'patch', safe_restore: true };
  const b = { ...a, path: 'b', token: 'second' };
  const first = reviewedSelection([], a, true);
  assert.deepEqual(reviewedSelection(first, b), first);
  const both = reviewedSelection(first, b, true);
  assert.deepEqual(both, [{ path: 'a', turn: 7, token: 'first' }, { path: 'b', turn: 7, token: 'second' }]);
  assert.deepEqual(reviewedSelection(both, a), both);
  assert.deepEqual(reviewedSelection(both, b, false), first);
  assert.deepEqual(reviewedSelection(both, { ...b, turn: 8 }), []);
  assert.deepEqual(reviewedSelection(both, { ...b, token: 'changed' }), first);
  for (const change of [{ safe_restore: false }, { truncated: true }, { diff: '' }, { token: '' }]) {
    assert.deepEqual(reviewedSelection(both, { ...b, ...change }, true), first);
  }
});

test('checkpoint comparison partitions shared and unique modified paths deterministically', () => {
  const diff = compareCheckpoints(
    { turn: 4, files: ['src/b.rs', 'src/a.rs', 'src/shared.rs'] },
    { turn: 7, files: ['src/shared.rs', 'src/c.rs'] },
  );
  assert.deepEqual(diff, {
    leftTurn: 4,
    rightTurn: 7,
    shared: ['src/shared.rs'],
    onlyLeft: ['src/a.rs', 'src/b.rs'],
    onlyRight: ['src/c.rs'],
  });
});
