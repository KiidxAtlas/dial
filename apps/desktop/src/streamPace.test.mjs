import assert from 'node:assert/strict';
import test from 'node:test';
import { revealGroups } from './streamPace.ts';

test('streaming emphasizes only appended phrases, never rewrites or large pastes', () => {
  const before = 'Already visible.';
  const text = before + ' Here is 🐈 again.';
  const groups = revealGroups(before, text, 100);
  assert.deepEqual(groups.map(({ from, to }) => text.slice(from, to)), ['Here is 🐈', 'again.']);
  assert.ok(groups[1].started > groups[0].started);
  for (const next of [before, 'Other text here instead.', before + 'x'.repeat(2500)]) {
    assert.deepEqual(revealGroups(before, next, 100), []);
  }
  const burst = revealGroups('', 'word '.repeat(300), 100);
  assert.ok(burst.length <= 12);
  assert.ok(burst.at(-1).started - 100 < 120);
  assert.equal(burst.at(-1).to, 1499);
});

test('overlapping bursts stay in reading order without accumulating a typing backlog', () => {
  let before = '';
  let lastStart = 0;
  for (let now = 0; now < 500; now += 8) {
    const text = before + 'word '.repeat(40);
    const groups = revealGroups(before, text, now, lastStart);
    assert.ok(groups[0].started >= lastStart);
    lastStart = groups.at(-1).started;
    assert.ok(lastStart - now < 120);
    before = text;
  }
});
