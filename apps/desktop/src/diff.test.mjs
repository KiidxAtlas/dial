import test from 'node:test';
import assert from 'node:assert/strict';
import { checkpointPreview } from './diff.ts';

test('checkpoint preview keeps complete lines up to the line and UTF-8 limits', () => {
  for (const text of ['+a\n'.repeat(2000), '🌱'.repeat(131071) + 'abc\n']) {
    assert.deepEqual(checkpointPreview(text), { diff: text, truncated: false });
    assert.deepEqual(checkpointPreview(text + 'x'), { diff: text, truncated: true });
  }
  assert.deepEqual(checkpointPreview('head\n+' + '🌱'.repeat(131072)), { diff: 'head\n', truncated: true });
});
